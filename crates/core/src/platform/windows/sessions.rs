//! Processes and audio sessions: an app's device and volume-mixer entries, and the cable's "Listen to this
//! device" stream.

use std::collections::HashSet;

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, AudioSessionStateInactive, DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
    ISimpleAudioVolume, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoTaskMemFree};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::core::Interface;

use super::devices::{describe, enumerator};
use crate::devices::Endpoint;
use crate::sessions::{Process, find_app, tree};

pub fn processes() -> Vec<Process> {
    let mut out = Vec::new();
    // SAFETY: toolhelp snapshot owned and closed here; the entry struct is properly sized.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snapshot, &mut entry).is_ok();
        while ok {
            let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            out.push(Process {
                pid: entry.th32ProcessID,
                parent: entry.th32ParentProcessID,
                name: String::from_utf16_lossy(&entry.szExeFile[..len]),
            });
            ok = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    out
}

fn for_each_session(mut f: impl FnMut(&IMMDevice, &IAudioSessionControl2)) -> windows::core::Result<()> {
    // SAFETY: COM calls on interfaces we own.
    unsafe {
        let devices = enumerator()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..devices.GetCount()? {
            let device = devices.Item(i)?;
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let sessions = manager.GetSessionEnumerator()?;
            for j in 0..sessions.GetCount()? {
                if let Ok(control) = sessions.GetSession(j)?.cast::<IAudioSessionControl2>() {
                    f(&device, &control);
                }
            }
        }
    }
    Ok(())
}

/// On all devices.
pub fn app_volumes(tree: &HashSet<u32>) -> Vec<ISimpleAudioVolume> {
    let mut out = Vec::new();
    let _ = for_each_session(|_, control| {
        // SAFETY: querying our own session control.
        if unsafe { control.GetProcessId() }.is_ok_and(|pid| tree.contains(&pid))
            && let Ok(volume) = control.cast::<ISimpleAudioVolume>()
        {
            out.push(volume);
        }
    });
    out
}

pub fn listen_volumes() -> Vec<ISimpleAudioVolume> {
    let mut out = Vec::new();
    let _ = for_each_session(|_, control| {
        // SAFETY: the display name string is allocated by COM and freed here.
        let name = unsafe {
            control.GetDisplayName().map(|p| {
                let s = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as _));
                s
            })
        };
        if name.is_ok_and(|n| n.contains("CABLE Output"))
            && let Ok(volume) = control.cast::<ISimpleAudioVolume>()
        {
            out.push(volume);
        }
    });
    out
}

/// An active session wins over an idle one.
/// Every session of the app's processes with its device: playing ones first, ended ones last.
pub fn app_sessions(tree: &HashSet<u32>) -> Vec<(u32, Endpoint)> {
    let mut found = Vec::new();
    let _ = for_each_session(|device, control| {
        // SAFETY: querying our own session control.
        let (pid, state) = unsafe { (control.GetProcessId(), control.GetState()) };
        if let Ok(pid) = pid
            && tree.contains(&pid)
        {
            let rank = match state {
                Ok(s) if s == AudioSessionStateActive => 0,
                Ok(s) if s == AudioSessionStateInactive => 1,
                _ => 2,
            };
            found.push((rank, pid, device.clone()));
        }
    });
    found.sort_by_key(|(rank, ..)| *rank);
    found.into_iter().filter_map(|(_, pid, device)| Some((pid, describe(&device).ok()?))).collect()
}

/// Where the app's own process plays: Spotify's videos come from a helper process that may play elsewhere, and
/// the first session found used to be the helper's (2026-12-15).
pub fn app_endpoint(root: u32, tree: &HashSet<u32>) -> Option<Endpoint> {
    let sessions = app_sessions(tree);
    sessions.iter().find(|(pid, _)| *pid == root).or(sessions.first()).map(|(_, e)| e.clone())
}

/// Looked up afresh on every call: a restarted app gets new sessions, and older controls silently point at the
/// dead ones.
pub fn app_volumes_by_name(app: &str) -> Vec<ISimpleAudioVolume> {
    let procs = processes();
    find_app(app, &procs).map(|root| app_volumes(&tree(root.pid, &procs))).unwrap_or_default()
}

pub fn get(controls: &[ISimpleAudioVolume]) -> Vec<f32> {
    // SAFETY: reading our own controls.
    controls.iter().filter_map(|c| unsafe { c.GetMasterVolume() }.ok()).collect()
}

pub fn set(controls: &[ISimpleAudioVolume], value: f32) {
    for control in controls {
        // SAFETY: setting our own control.
        let _ = unsafe { control.SetMasterVolume(value, std::ptr::null()) };
    }
}

pub fn muted(controls: &[ISimpleAudioVolume]) -> Vec<bool> {
    // SAFETY: reading our own controls.
    controls.iter().filter_map(|c| unsafe { c.GetMute() }.ok().map(|m| m.as_bool())).collect()
}

pub fn set_mute(controls: &[ISimpleAudioVolume], mute: bool) {
    for control in controls {
        // SAFETY: setting our own control.
        let _ = unsafe { control.SetMute(mute, std::ptr::null()) };
    }
}

pub fn is_running(pid: u32) -> bool {
    processes().iter().any(|p| p.pid == pid)
}
