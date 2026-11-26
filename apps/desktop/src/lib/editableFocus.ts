export type EditableLike = {
  tagName?: string;
  type?: string;
  disabled?: boolean;
  readOnly?: boolean;
  isContentEditable?: boolean;
  getAttribute?: (name: string) => string | null;
};

export type FocusEventLike = {
  target?: unknown;
  relatedTarget?: unknown;
};

type EventSourceLike = {
  addEventListener: (type: string, listener: (event: FocusEventLike) => void) => void;
  removeEventListener: (type: string, listener: (event: FocusEventLike) => void) => void;
};

export type EditableFocusEnvironment = {
  document: EventSourceLike & {
    readonly activeElement: EditableLike | null;
    hasFocus?: () => boolean;
  };
  window: EventSourceLike;
};

const NON_TEXT_INPUT_TYPES = new Set([
  "button",
  "checkbox",
  "color",
  "file",
  "hidden",
  "image",
  "radio",
  "range",
  "reset",
  "submit",
]);

function asEditableLike(value: unknown): EditableLike | null {
  return value !== null && typeof value === "object" ? (value as EditableLike) : null;
}

export function isEditableElement(element: EditableLike | null | undefined): boolean {
  if (!element || element.disabled || element.readOnly) return false;
  const tag = element.tagName?.toUpperCase();
  if (tag === "TEXTAREA") return true;
  if (tag === "INPUT") {
    const type = (element.type ?? "text").toLowerCase();
    return !NON_TEXT_INPUT_TYPES.has(type);
  }
  if (typeof element.isContentEditable === "boolean") {
    return element.isContentEditable;
  }
  const attr = element.getAttribute?.("contenteditable");
  if (attr === null || attr === undefined) return false;
  const normalized = attr.toLowerCase();
  return normalized === "" || normalized === "true" || normalized === "plaintext-only";
}

export function trackEditableFocus(
  env: EditableFocusEnvironment,
  onChange: (focused: boolean) => void,
): () => void {
  let last = false;
  const report = (next: boolean) => {
    if (next === last) return;
    last = next;
    onChange(next);
  };

  const onFocusIn = (event: FocusEventLike) => {
    report(isEditableElement(asEditableLike(event.target) ?? env.document.activeElement));
  };
  const onFocusOut = (event: FocusEventLike) => {
    report(isEditableElement(asEditableLike(event.relatedTarget)));
  };
  const onWindowBlur = () => report(false);
  const onWindowFocus = () => report(isEditableElement(env.document.activeElement));

  env.document.addEventListener("focusin", onFocusIn);
  env.document.addEventListener("focusout", onFocusOut);
  env.window.addEventListener("blur", onWindowBlur);
  env.window.addEventListener("focus", onWindowFocus);

  if (env.document.hasFocus?.() !== false) {
    report(isEditableElement(env.document.activeElement));
  }

  return () => {
    env.document.removeEventListener("focusin", onFocusIn);
    env.document.removeEventListener("focusout", onFocusOut);
    env.window.removeEventListener("blur", onWindowBlur);
    env.window.removeEventListener("focus", onWindowFocus);
    report(false);
  };
}
