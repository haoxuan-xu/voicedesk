import React from "react";
import ReactDOM from "react-dom/client";
import "@/i18n";
import { AskCard } from "@/components/dictation/AskCard";
import { subscribeSettings } from "@/services/settings";
import { getThemePreference } from "@/services/theme";
import "./ask-card.css";

const media = window.matchMedia("(prefers-color-scheme: dark)");

function syncTheme() {
  const preference = getThemePreference();
  const isDark = preference === "dark" || (preference === "system" && media.matches);
  document.documentElement.classList.toggle("dark", isDark);
}

syncTheme();
subscribeSettings((key) => {
  if (key === "theme") syncTheme();
});
media.addEventListener("change", syncTheme);

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <AskCard />
  </React.StrictMode>,
);
