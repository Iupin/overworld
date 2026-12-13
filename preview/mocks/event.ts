// Stand-in for @tauri-apps/api/event: a local bus the harness can emit on.

export type UnlistenFn = () => void;
type Handler = (e: { event: string; payload: unknown }) => void;

const handlers = new Map<string, Set<Handler>>();

export async function listen<T>(event: string, handler: (e: { event: string; payload: T }) => void): Promise<UnlistenFn> {
  const set = handlers.get(event) ?? new Set<Handler>();
  set.add(handler as Handler);
  handlers.set(event, set);
  return () => set.delete(handler as Handler);
}

export function emit(event: string, payload: unknown) {
  handlers.get(event)?.forEach((h) => h({ event, payload }));
}
