import { FitAddon } from "@xterm/addon-fit";
import { WebglAddon } from "@xterm/addon-webgl";
import type { Terminal } from "@xterm/xterm";
import type { Screen, TerminalSize } from "../daemon/api";
import { colors, theme } from "./colors";
import { connect, createTerminal, onTyped } from "./emulator";
import type { TerminalInput, TerminalLink, Terminals } from "./link";

/** Agents print their screen again after each new size, so wait until the window has one. */
const RESIZE_AFTER = 100;

/**
 * What a program should know about a terminal of this size, in pixels, before the terminal is shown.
 * One that hears of another size while it starts draws its first screen twice.
 */
export function screenOf(width: number, height: number): Screen {
  const box = document.createElement("div");
  box.style.cssText = `position: fixed; visibility: hidden; width: ${width}px; height: ${height}px`;
  document.body.append(box);
  const terminal = new TerminalScreen(box);
  const screen = terminal.screen();
  terminal.dispose();
  box.remove();
  return screen;
}

/** A terminal that fills an element of the page. */
export class TerminalScreen {
  #terminal: Terminal;
  #fit = new FitAddon();
  #link: TerminalLink | null = null;
  #size: TerminalSize = { columns: 80, rows: 24 };
  #isDark = window.matchMedia("(prefers-color-scheme: dark)");
  #leaving = new AbortController();

  /** The element must not have a padding, and no other content. */
  constructor(box: HTMLElement) {
    const terminal = createTerminal();
    this.#terminal = terminal;
    terminal.options.theme = theme(this.#isDark.matches);
    terminal.open(box);
    terminal.loadAddon(this.#fit);
    this.#draw();
    this.#resize();
    onTyped(terminal, (data) => this.#send({ type: "typed", data }));

    const { signal } = this.#leaving;
    const onFocus = () => this.#tellFocus();
    terminal.textarea?.addEventListener("focus", onFocus, { signal });
    terminal.textarea?.addEventListener("blur", onFocus, { signal });
    this.#isDark.addEventListener("change", () => this.#recolor(), { signal });

    let waiting = 0;
    const sizes = new ResizeObserver(() => {
      clearTimeout(waiting);
      waiting = window.setTimeout(() => this.#resize(), RESIZE_AFTER);
    });
    sizes.observe(box);
    signal.addEventListener("abort", () => {
      clearTimeout(waiting);
      sizes.disconnect();
    });
  }

  /** Shows this session's terminal, or shows it again after its connection was lost. */
  show(terminals: Terminals, session: string, onLost: (reason: string) => void): void {
    this.#link?.close();
    const link = connect(this.#terminal, terminals, session, this.screen(), (reason) => {
      if (this.#link !== link) {
        return;
      }
      // From now on, only this window decides the size.
      this.#link = null;
      this.#terminal.resize(this.#size.columns, this.#size.rows);
      if (reason !== null) {
        onLost(reason);
      }
    });
    this.#link = link;
    this.#tellFocus();
  }

  /** What a program that starts now should know. */
  screen(): Screen {
    return { size: this.#size, colors: colors(this.#isDark.matches) };
  }

  focus(): void {
    this.#terminal.focus();
  }

  dispose(): void {
    this.#link?.close();
    this.#leaving.abort();
    this.#terminal.dispose();
  }

  #send(input: TerminalInput): void {
    this.#link?.send(input);
  }

  #tellFocus(): void {
    const isFocused = document.hasFocus() && document.activeElement === this.#terminal.textarea;
    this.#send({ type: "focus", data: isFocused });
  }

  /** The browser takes the drawing area away if it needs the memory. */
  #draw(): void {
    const webgl = new WebglAddon();
    webgl.onContextLoss(() => {
      webgl.dispose();
      this.#draw();
    });
    this.#terminal.loadAddon(webgl);
  }

  #resize(): void {
    const fitting = this.#fit.proposeDimensions();
    if (!fitting) {
      return;
    }
    const size = { columns: fitting.cols, rows: fitting.rows };
    if (size.columns === this.#size.columns && size.rows === this.#size.rows) {
      return;
    }
    this.#size = size;
    if (this.#link) {
      // It arrives again in front of the output that has this size.
      this.#send({ type: "size", data: size });
    } else {
      this.#terminal.resize(size.columns, size.rows);
    }
  }

  #recolor(): void {
    const isDark = this.#isDark.matches;
    this.#terminal.options.theme = theme(isDark);
    this.#send({ type: "colors", data: colors(isDark) });
  }
}
