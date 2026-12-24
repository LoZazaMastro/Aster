import { useLayoutEffect, useState, type RefObject } from "react";
import { noticesThatFit } from "./noticeQueue";

// Each theme reserves transparent space above and below its painted surface.
// Only borrow that space when a stack would run off the opposite edge.
function fitNotices(stack: HTMLElement, height: number) {
  const banners = [...stack.querySelectorAll<HTMLElement>(".aster-toast")];
  if (!banners.length) return new Set<string>();
  const style = getComputedStyle(stack);
  const inset = parseFloat(style.flexDirection === "column-reverse" ? style.bottom : style.top);
  const measured = banners.map(banner => {
    const zoom = parseFloat(getComputedStyle(banner).zoom) || 1;
    const box = banner.offsetHeight;
    const surface = banner.querySelector<HTMLElement>('[data-part="surface"]');
    const gap = surface && !banner.classList.contains("aster-notification-call")
      ? Math.max(0, Math.min(surface.offsetTop, box - surface.offsetTop - surface.offsetHeight)) : 0;
    const padding = Math.max(0, gap - 4);
    const meta = banner.closest<HTMLElement>("[data-notice-id]")?.dataset;
    return { banner, zoom, box, padding, edge: (gap - padding) * zoom, height: (box - 2 * padding) * zoom,
      id: meta?.noticeId ?? "", priority: !!meta?.priority, waiting: !!meta?.waiting, leaving: !!meta?.leaving };
  });
  const fixed = measured.filter(row => !row.id);
  const available = height - (inset || 0) - fixed.reduce((sum, row) => sum + row.height, 0);
  const admitted = noticesThatFit(measured.filter(row => !!row.id), available, fixed.length > 0);
  const rows = measured.filter(row => !row.waiting);
  if (!rows.length) return admitted;
  const last = rows[rows.length - 1];
  const end = last.padding * last.zoom;
  const overflow = rows.reduce((sum, row) => sum + row.box * row.zoom, inset - height - end);
  const room = rows.reduce((sum, row) => sum + 2 * row.padding * row.zoom, -end);
  const fraction = overflow > 0 && room > 0 ? Math.min(1, overflow / room) : 0;
  for (const { banner, padding } of rows) {
    const trim = fraction * padding;
    banner.style.marginBlock = trim ? `-${trim}px` : "";
  }
  return admitted;
}

// A streamed desktop is resampled as a whole. Measure the viewport hosting
// the banner, including when a portal moves it to the Control Center.
export function useNoticeScale(surface: RefObject<HTMLDivElement | null>, target?: HTMLElement) {
  const [layout, setLayout] = useState(() => ({ visible: new Set<string>(), waiting: new Set<string>() }));
  useLayoutEffect(() => {
    const node = surface.current;
    const host = node?.ownerDocument.defaultView;
    if (!node || !host) return;
    const fit = () => {
      const admitted = new Set<string>();
      for (const stack of node.querySelectorAll<HTMLElement>(".toasts")) {
        for (const id of fitNotices(stack, host.innerHeight)) admitted.add(id);
      }
      const waiting = new Set<string>();
      for (const row of node.querySelectorAll<HTMLElement>("[data-notice-id]:not([data-leaving])")) {
        const id = row.dataset.noticeId;
        if (id && !admitted.has(id)) waiting.add(id);
      }
      const same = (a: Set<string>, b: Set<string>) => a.size === b.size && [...a].every(id => b.has(id));
      setLayout(previous => same(previous.visible, admitted) && same(previous.waiting, waiting)
        ? previous : { visible: admitted, waiting });
    };
    const resize = () => {
      const scale = Math.max(1, Math.min(host.innerWidth / 1920, host.innerHeight / 1080));
      node.style.setProperty("--notice-viewport", String(scale));
      fit();
    };
    resize();
    const changes = new MutationObserver(fit);
    changes.observe(node, { childList: true, subtree: true, attributes: true, attributeFilter: ["data-size", "data-theme", "data-leaving"] });
    host.addEventListener("resize", resize);
    return () => {
      changes.disconnect();
      host.removeEventListener("resize", resize);
    };
  }, [surface, target]);
  return layout;
}
