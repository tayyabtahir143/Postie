import { createTheme, type MantineColorsTuple } from "@mantine/core";
import type { ThemeName } from "./api";

const rust: MantineColorsTuple = ["#fdf1ea", "#f6e0d4", "#ecbea6", "#e39a75", "#db7b4b", "#d66831", "#c2562a", "#a8471f", "#8f3b18", "#75300f"];

/** Accent choices shown in Settings. Each is a ten-shade scale Mantine can theme with. */
export const accents: { id: string; label: string }[] = [
  { id: "rust", label: "Rust" },
  { id: "teal", label: "Teal" },
  { id: "indigo", label: "Indigo" },
  { id: "grape", label: "Plum" },
  { id: "green", label: "Forest" },
  { id: "pink", label: "Rose" },
];

export const themeNames: { value: ThemeName; label: string }[] = [
  { value: "normal", label: "Normal" },
  { value: "light", label: "Light" },
  { value: "dark", label: "Dark" },
  { value: "auto", label: "Follow system" },
];

export function buildTheme(accent: string) {
  return createTheme({
    primaryColor: accents.some((a) => a.id === accent) ? accent : "rust",
    primaryShade: { light: 7, dark: 4 },
    colors: { rust },
    defaultRadius: "md",
    fontFamily: 'system-ui, "Cantarell", "Inter", sans-serif',
    headings: { fontWeight: "650" },
    cursorType: "pointer",
  });
}

/** Normal is the warm paper look, Light is crisp white, Dark is dark. */
export function resolveTheme(theme: ThemeName, systemDark: boolean): { scheme: "light" | "dark"; surface: "normal" | "light" | "dark" } {
  if (theme === "dark" || (theme === "auto" && systemDark)) return { scheme: "dark", surface: "dark" };
  if (theme === "light") return { scheme: "light", surface: "light" };
  return { scheme: "light", surface: "normal" };
}
