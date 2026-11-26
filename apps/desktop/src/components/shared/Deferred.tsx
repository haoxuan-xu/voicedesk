import { useDeferredValue, type ReactNode } from "react";

export function Deferred({ children }: { children: ReactNode }) {
  const isReady = useDeferredValue(true, false);
  return isReady ? children : null;
}
