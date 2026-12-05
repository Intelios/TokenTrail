// Session-scoped scroll bookmark for the Models list.
// Only survives a round-trip from /models into a model card and back via
// "← All models" (or history Back); navigating to another section or clicking
// "Models" in the top nav clears it so the list opens fresh at the top.
let savedY: number | null = null;
let armed = false;

/** Remember the list's scroll offset before drilling into a model card. */
export function saveModelsScroll(y: number): void {
  savedY = y;
  armed = false;
}

/** Discard any remembered scroll offset (leaving the models flow or via top nav). */
export function clearModelsScroll(): void {
  savedY = null;
  armed = false;
}

/** Allow the next /models mount to restore the saved offset (if one was saved). */
export function armModelsScroll(): void {
  if (savedY !== null) armed = true;
}

/** Consume the pending restore on /models mount; returns null for a fresh visit. */
export function takeModelsScroll(): number | null {
  const y = armed ? savedY : null;
  savedY = null;
  armed = false;
  return y;
}
