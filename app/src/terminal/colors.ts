import type { ITheme } from "@xterm/xterm";
import type { Colors } from "../daemon/api";

/** The background and the text are the same as in styles.css. */
const LIGHT = {
  background: "#f3f5f7",
  foreground: "#12181f",
  cursor: "#12181f",
  cursorAccent: "#f3f5f7",
  selectionBackground: "#b9d2f5",
  black: "#12181f",
  red: "#b3261e",
  green: "#1a6e36",
  yellow: "#855300",
  blue: "#1c5cc0",
  magenta: "#8a3a9e",
  cyan: "#0a6b7c",
  white: "#6a7682",
  brightBlack: "#53606c",
  brightRed: "#c4302b",
  brightGreen: "#1e7a3d",
  brightYellow: "#965e00",
  brightBlue: "#2f6fd6",
  brightMagenta: "#9c49b0",
  brightCyan: "#0b7a8d",
  brightWhite: "#7d8894",
} satisfies ITheme;

const DARK = {
  background: "#0f1317",
  foreground: "#e9eef3",
  cursor: "#e9eef3",
  cursorAccent: "#0f1317",
  selectionBackground: "#2f4a72",
  black: "#2c343d",
  red: "#ff9d92",
  green: "#6fd28a",
  yellow: "#ffb35c",
  blue: "#82b4ff",
  magenta: "#d8a6f0",
  cyan: "#6fd0de",
  white: "#c6d0d9",
  brightBlack: "#7f8b97",
  brightRed: "#ffb8b0",
  brightGreen: "#93e3a8",
  brightYellow: "#ffc985",
  brightBlue: "#a9ccff",
  brightMagenta: "#e6c3f7",
  brightCyan: "#99e2ec",
  brightWhite: "#ffffff",
} satisfies ITheme;

export function theme(isDark: boolean): ITheme {
  return isDark ? DARK : LIGHT;
}

/** What a program is told if it asks, for example to choose its own light or dark theme. */
export function colors(isDark: boolean): Colors {
  const { foreground, background } = isDark ? DARK : LIGHT;
  return { foreground, background };
}
