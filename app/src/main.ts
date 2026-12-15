import { mount } from "svelte";
import App from "./App.svelte";
import "./app.css";
import { look } from "./lib/look.svelte";

look.apply();

mount(App, { target: document.getElementById("app")! });
