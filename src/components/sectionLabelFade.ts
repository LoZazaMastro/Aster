export function observeSectionLabels(root: HTMLElement) {
  const labels = Array.from(root.querySelectorAll<HTMLElement>("[data-section-label]"));
  const measure = (label: HTMLElement) => {
    label.toggleAttribute("data-label-clipped", label.scrollWidth > label.clientWidth);
  };
  const resize = new ResizeObserver((entries) => {
    for (const { target } of entries) measure(target as HTMLElement);
  });
  for (const label of labels) {
    measure(label);
    resize.observe(label);
  }
  let active = true;
  void document.fonts.ready.then(() => { if (active) labels.forEach(measure); });
  return () => { active = false; resize.disconnect(); };
}
