// Actions that cannot be undone are confirmed in their own button: the first
// click turns it into the question, the second one acts. That keeps the
// question next to the finger or pointer instead of in a browser dialog.

/** Without a second click the button returns to normal after this time. */
const ARMED_MS = 4000;
/** A double click must not answer the question it has just raised. */
const SETTLE_MS = 400;

/**
 * question() returns the text the button asks with, or null if nothing would
 * be lost and act() can run right away.
 */
export function confirmInPlace(button, question, act) {
  let armed = null;
  const disarm = () => {
    if (!armed) return;
    clearTimeout(armed.timer);
    button.replaceChildren(...armed.content);
    if (armed.ariaLabel !== null) button.setAttribute("aria-label", armed.ariaLabel);
    button.classList.remove("armed");
    armed = null;
  };
  button.addEventListener("click", () => {
    if (armed) {
      if (performance.now() - armed.since < SETTLE_MS) return;
      disarm();
      act();
      return;
    }
    const text = question();
    if (text === null) {
      act();
      return;
    }
    armed = {
      content: [...button.childNodes],
      ariaLabel: button.getAttribute("aria-label"),
      since: performance.now(),
      timer: setTimeout(disarm, ARMED_MS),
    };
    button.textContent = text;
    // Otherwise a screen reader would keep announcing the idle label.
    if (armed.ariaLabel !== null) button.setAttribute("aria-label", text);
    button.classList.add("armed");
  });
  button.addEventListener("blur", disarm);
}
