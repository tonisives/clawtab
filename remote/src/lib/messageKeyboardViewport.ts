// Safari can dismiss its keyboard without blurring the iframe's input.
// Measure the outer viewport; an iframe's viewport does not shrink on iOS.
export function observeMessageKeyboard(
  browser: Window,
  target: () => HTMLElement | null,
  onChange: (visible: boolean, dismissed: boolean) => void,
) {
  const viewport = browser.visualViewport;
  if (!viewport) return;
  let pending = 0;
  let visible = false;
  const resize = () => {
    // Record the transition while the menu that triggered it is still open.
    // A clipboard read can finish before the next animation frame.
    if (Math.abs(viewport.scale - 1) > 0.05) return;
    const next = browser.innerHeight - viewport.height > 100;
    if (next !== visible) {
      const dismissed = visible && !next;
      visible = next;
      onChange(visible, dismissed);
    }
    browser.cancelAnimationFrame(pending);
    pending = browser.requestAnimationFrame(() => {
      const element = target();
      // Keep the shell and toolbar above Safari's keyboard and form controls.
      if (element) element.style.maxHeight = visible
        ? `${Math.max(0, viewport.offsetTop + viewport.height - element.getBoundingClientRect().top)}px` : "";
    });
  };
  resize();
  viewport.addEventListener("resize", resize);
  viewport.addEventListener("scroll", resize);
  browser.addEventListener("resize", resize);
  return () => {
    browser.cancelAnimationFrame(pending);
    viewport.removeEventListener("resize", resize);
    viewport.removeEventListener("scroll", resize);
    browser.removeEventListener("resize", resize);
    const element = target();
    if (element) element.style.maxHeight = "";
  };
}
