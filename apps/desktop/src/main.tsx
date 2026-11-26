import React from "react";
import ReactDOM from "react-dom/client";
import "@/i18n";
import App from "./App";
import { revealStartupWindowIfNeeded } from "@/lib/appBehavior";
import { BACKDROP_CHANGE, BACKDROP_FADE_MS, BACKDROP_OPACITY, backdropDepth } from "@/lib/backdrop";
import { subscribeSettings } from "@/services/settings";
import { getThemePreference } from "@/services/theme";
import {
  setWindowBackground,
  setWindowTheme,
  shouldStartHidden,
  showWindow,
} from "@/services/window";

const media = matchMedia("(prefers-color-scheme: dark)");
const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");

const THEME_FADE_MS = 200;
document.documentElement.style.setProperty("--theme-fade", `${THEME_FADE_MS}ms`);

let wantedBackground = "";
let nativeBackground = "";
let isSettingBackground = false;
async function setNativeBackground(color: string) {
  wantedBackground = color;
  if (isSettingBackground) return;
  isSettingBackground = true;
  try {
    while (nativeBackground !== wantedBackground) {
      const next = wantedBackground;
      await setWindowBackground(next);
      nativeBackground = next;
    }
  } finally {
    isSettingBackground = false;
  }
}

function pageBackground(): number[] {
  const channels = getComputedStyle(document.documentElement)
    .getPropertyValue("--shell")
    .trim()
    .match(/^#(..)(..)(..)$/);
  const dim = (1 - BACKDROP_OPACITY) ** backdropDepth();
  return (channels?.slice(1) ?? ["ff", "ff", "ff"]).map((channel) => parseInt(channel, 16) * dim);
}

let shownBackground: number[] | undefined;
let backgroundFrame = 0;
function syncBackground(fadeMs = 0) {
  const from = shownBackground;
  const start = performance.now();
  cancelAnimationFrame(backgroundFrame);
  const to = pageBackground();
  const step = (now: number) => {
    const progress = from && fadeMs > 0 ? Math.min(1, Math.max(0, (now - start) / fadeMs)) : 1;
    shownBackground = to.map((channel, index) =>
      from ? from[index] + (channel - from[index]) * progress : channel,
    );
    const color = shownBackground
      .map((channel) => Math.floor(channel).toString(16).padStart(2, "0"))
      .join("");
    setNativeBackground(`#${color}`).catch(console.error);
    if (progress < 1) backgroundFrame = requestAnimationFrame(step);
  };
  step(start);
}

function isDarkWanted() {
  const preference = getThemePreference();
  return preference === "system" ? media.matches : preference === "dark";
}

async function syncTheme(fadeMs = 0) {
  const isDark = isDarkWanted();
  const root = document.documentElement;
  if (root.classList.contains("dark") !== isDark) {
    if (fadeMs > 0 && !reducedMotion.matches && "startViewTransition" in document) {
      root.classList.add("theme-switching");
      const transition = document.startViewTransition(() => {
        root.classList.toggle("dark", isDark);
      });
      transition.finished
        .finally(() => root.classList.remove("theme-switching"))
        .catch(console.error);
      await transition.ready.catch(() => transition.updateCallbackDone);
      requestAnimationFrame(() => syncBackground(fadeMs));
    } else {
      root.classList.toggle("dark", isDark);
      syncBackground();
    }
  } else if (!shownBackground) {
    syncBackground();
  }
  const preference = getThemePreference();
  await setWindowTheme(preference === "system" ? null : preference);
}

media.addEventListener("change", () => {
  syncTheme(THEME_FADE_MS).catch(console.error);
});
addEventListener(BACKDROP_CHANGE, () => {
  syncBackground(reducedMotion.matches ? 0 : BACKDROP_FADE_MS);
});
subscribeSettings((key) => {
  if (key === "theme") syncTheme(THEME_FADE_MS).catch(console.error);
});
syncTheme()
  .catch(console.error)
  .finally(() => revealStartupWindowIfNeeded({ shouldStartHidden, showWindow }))
  .catch(console.error);

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
