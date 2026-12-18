import { useEffect, useRef } from "react";
import { externalStoreStatus, type ExternalStoreStatus } from "./asterApi";

export function useEaConnection(active: boolean, onStatus: (status: ExternalStoreStatus) => void) {
  const receive = useRef(onStatus);
  receive.current = onStatus;
  useEffect(() => {
    if (!active) return;
    let mounted = true;
    let pending = false;
    const refresh = async () => {
      if (pending || document.hidden) return;
      pending = true;
      try {
        const status = await externalStoreStatus("ea");
        if (mounted) receive.current(status);
      } catch {
        // The next focus or poll retries when the desktop bridge becomes available.
      } finally { pending = false; }
    };
    void refresh();
    const timer = window.setInterval(refresh, 4000);
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      mounted = false;
      window.clearInterval(timer);
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, [active]);
}
