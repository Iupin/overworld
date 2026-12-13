// Stand-in for @tauri-apps/api/window: records what the title bar asks for.

export interface Window {
  minimize(): Promise<void>;
  toggleMaximize(): Promise<void>;
  close(): Promise<void>;
  isMaximized(): Promise<boolean>;
  onResized(handler: () => void): Promise<() => void>;
}

const calls: string[] = [];
(window as unknown as { __windowCalls: string[] }).__windowCalls = calls;

const win: Window = {
  minimize: async () => void calls.push("minimize"),
  toggleMaximize: async () => void calls.push("toggleMaximize"),
  close: async () => void calls.push("close"),
  isMaximized: async () => false,
  onResized: async () => () => {},
};

export const getCurrentWindow = () => win;
