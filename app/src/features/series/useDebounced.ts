import { useEffect, useState } from "react";

/** How long a typed value stays still before its cost is asked again. */
export const ESTIMATE_DELAY_MS = 300;

/** A value that follows `value` after it stayed still for `delayMs`. */
export function useDebounced<T>(value: T, delayMs: number = ESTIMATE_DELAY_MS): T {
  const [debounced, setDebounced] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setDebounced(value), delayMs);
    return () => clearTimeout(timer);
  }, [value, delayMs]);
  return debounced;
}
