// Event subscriptions held by a component: each subscription's failure is handled at once
// (never an unhandled rejection), and stopping removes every listener, including one whose
// subscription completes only after the stop.

type Unlisten = () => void;

/**
 * Keeps the listeners from `subscriptions` until the returned function is called.
 * `onError` receives a failed subscription; without it the failure is ignored (the view
 * still works, it just misses live updates).
 */
export function keepListening(
  subscriptions: Promise<Unlisten>[],
  onError?: (e: unknown) => void,
): () => void {
  let stopped = false;
  const held: Unlisten[] = [];
  const release = (unlisten: Unlisten) => {
    try {
      unlisten();
    } catch {
      // Already gone; nothing to undo.
    }
  };
  for (const subscription of subscriptions) {
    subscription.then(
      (unlisten) => (stopped ? release(unlisten) : held.push(unlisten)),
      (e) => onError?.(e),
    );
  }
  return () => {
    stopped = true;
    for (const unlisten of held.splice(0)) release(unlisten);
  };
}
