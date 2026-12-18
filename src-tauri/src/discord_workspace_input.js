(action => {
  if (!["https://discord.com", "https://www.discord.com"].includes(location.origin) || !location.pathname.startsWith("/channels/")) return;
  const current = document.activeElement;
  if (current?.matches("input,textarea,[contenteditable=true]")) return;
  const items = [...document.querySelectorAll('a[href],button,[role=button],[role=treeitem],[role=tab],[role=listitem][tabindex]')]
    .filter(el => el.getClientRects().length && !el.matches(":disabled,[aria-disabled=true]"));
  if (!items.length) return;
  if (action === "a" && items.includes(current)) { current.click(); return; }
  let target = items[0];
  if (items.includes(current)) {
    const center = el => { const r = el.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; };
    const [x, y] = center(current);
    const horizontal = action === "left" || action === "right";
    const sign = action === "up" || action === "left" ? -1 : 1;
    let best = Infinity;
    for (const el of items) {
      const [cx, cy] = center(el);
      const primary = sign * (horizontal ? cx - x : cy - y);
      const score = primary + 3 * Math.abs(horizontal ? cy - y : cx - x);
      if (primary > 1 && score < best) { target = el; best = score; }
    }
    if (!Number.isFinite(best)) return;
  }
  target.focus({preventScroll:true});
  target.scrollIntoView({block:"nearest", inline:"nearest"});
})
