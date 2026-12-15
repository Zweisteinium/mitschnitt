import { api } from "./api";

export type Theme = "dark" | "light";
export type Accent = "cyan" | "blue" | "violet" | "magenta";
export type Backdrop = "hex" | "grid" | "waves" | "flow" | "gradient";
type Choices = { theme: Theme; accent: Accent; backdrop: Backdrop };

const KEY = "look";
const saved: Partial<Choices> = JSON.parse(localStorage.getItem(KEY) ?? "{}");

/** Theme, accent and background. Kept in the webview, not the settings file, so it applies before the first paint. */
class Look {
  theme = $state<Theme>(saved.theme ?? "dark");
  accent = $state<Accent>(saved.accent ?? "cyan");
  backdrop = $state<Backdrop>(saved.backdrop ?? "hex");

  set<K extends keyof Choices>(key: K, value: Choices[K]) {
    (this as Choices)[key] = value;
    this.apply();
  }

  apply() {
    const root = document.documentElement.dataset;
    [root.theme, root.accent, root.bg] = [this.theme, this.accent, this.backdrop];
    localStorage.setItem(KEY, JSON.stringify({ theme: this.theme, accent: this.accent, backdrop: this.backdrop }));
    // The window's own title bar.
    api.setTheme(this.theme).catch(() => {});
  }
}

export const look = new Look();
