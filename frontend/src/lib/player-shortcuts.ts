const typed =
  'select, textarea, [contenteditable]:not([contenteditable="false"]), input:not([type="range"], [type="checkbox"], [type="radio"], [type="button"], [type="submit"], [type="reset"])';
const overlays = '[role="dialog"], [role="menu"], [role="listbox"]';
const pressable = 'button, summary, [role="button"], input:not([type="range"])';

/**
 * Whether a key pressed anywhere on the page belongs to what has focus rather
 * than to the player.
 */
export function pageKeepsKey(
  event: KeyboardEvent,
  player: HTMLElement,
  keyboardFocus: boolean,
) {
  if (
    event.defaultPrevented ||
    event.isComposing ||
    event.altKey ||
    event.ctrlKey ||
    event.metaKey ||
    document.querySelector('dialog:modal')
  )
    return true;
  const target = event.target;
  if (!(target instanceof Element)) return false;
  if (target.closest(`${typed}, ${overlays}`)) return true;
  switch (event.key) {
    case ' ':
      return keyboardFocus && !!target.closest(pressable);
    case 'ArrowUp':
    case 'ArrowDown':
      return (
        !player.contains(target) ||
        target.matches('input[type="range"], input[type="radio"]')
      );
    case 'ArrowLeft':
    case 'ArrowRight':
      return (
        target.matches('input[type="range"], input[type="radio"]') ||
        (target !== document.body &&
          target !== document.documentElement &&
          target.scrollWidth > target.clientWidth &&
          ['auto', 'scroll'].includes(getComputedStyle(target).overflowX))
      );
    default:
      return false;
  }
}
