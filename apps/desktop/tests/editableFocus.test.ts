import assert from "node:assert/strict";
import { test } from "node:test";
import {
  isEditableElement,
  trackEditableFocus,
  type EditableLike,
  type FocusEventLike,
} from "../src/lib/editableFocus.ts";

class FakeEventTarget {
  private listeners = new Map<string, Set<(event: FocusEventLike) => void>>();

  addEventListener(type: string, listener: (event: FocusEventLike) => void) {
    let set = this.listeners.get(type);
    if (!set) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(listener);
  }

  removeEventListener(type: string, listener: (event: FocusEventLike) => void) {
    this.listeners.get(type)?.delete(listener);
  }

  dispatch(type: string, event: FocusEventLike = {}) {
    for (const listener of this.listeners.get(type) ?? []) {
      listener(event);
    }
  }
}

function makeElement(spec: {
  tagName: string;
  type?: string;
  disabled?: boolean;
  readOnly?: boolean;
  isContentEditable?: boolean;
  contentEditableAttr?: string | null;
}): EditableLike {
  return {
    tagName: spec.tagName,
    type: spec.type,
    disabled: spec.disabled,
    readOnly: spec.readOnly,
    isContentEditable: spec.isContentEditable,
    getAttribute(name: string) {
      return name.toLowerCase() === "contenteditable" ? (spec.contentEditableAttr ?? null) : null;
    },
  };
}

test("isEditableElement recognizes textarea, text inputs, and contenteditable only when writable", () => {
  assert.equal(isEditableElement(null), false);
  assert.equal(isEditableElement(undefined), false);
  assert.equal(isEditableElement(makeElement({ tagName: "DIV" })), false);
  assert.equal(isEditableElement(makeElement({ tagName: "BUTTON" })), false);

  assert.equal(isEditableElement(makeElement({ tagName: "TEXTAREA" })), true);
  assert.equal(isEditableElement(makeElement({ tagName: "TEXTAREA", disabled: true })), false);
  assert.equal(isEditableElement(makeElement({ tagName: "TEXTAREA", readOnly: true })), false);

  for (const type of [undefined, "text", "search", "email", "url", "password", "tel", "number"]) {
    assert.equal(
      isEditableElement(makeElement({ tagName: "INPUT", type })),
      true,
      `input type=${String(type)}`,
    );
  }
  for (const type of [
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
  ]) {
    assert.equal(
      isEditableElement(makeElement({ tagName: "INPUT", type })),
      false,
      `non-text input type=${type}`,
    );
  }
  assert.equal(
    isEditableElement(makeElement({ tagName: "INPUT", type: "text", disabled: true })),
    false,
  );
  assert.equal(
    isEditableElement(makeElement({ tagName: "INPUT", type: "text", readOnly: true })),
    false,
  );

  assert.equal(isEditableElement(makeElement({ tagName: "DIV", isContentEditable: true })), true);
  assert.equal(isEditableElement(makeElement({ tagName: "DIV", isContentEditable: false })), false);
  assert.equal(isEditableElement(makeElement({ tagName: "DIV", contentEditableAttr: "" })), true);
  assert.equal(
    isEditableElement(makeElement({ tagName: "DIV", contentEditableAttr: "true" })),
    true,
  );
  assert.equal(
    isEditableElement(makeElement({ tagName: "DIV", contentEditableAttr: "plaintext-only" })),
    true,
  );
  assert.equal(
    isEditableElement(makeElement({ tagName: "DIV", contentEditableAttr: "false" })),
    false,
  );
});

test("trackEditableFocus reports initial autofocus, focus transitions, window blur/focus, and deduplicates", () => {
  const textarea = makeElement({ tagName: "TEXTAREA" });
  const input = makeElement({ tagName: "INPUT", type: "text" });
  const button = makeElement({ tagName: "BUTTON" });

  let activeElement: EditableLike | null = textarea;
  let windowFocused = true;
  const docTarget = new FakeEventTarget();
  const winTarget = new FakeEventTarget();

  const seen: boolean[] = [];
  const stop = trackEditableFocus(
    {
      document: {
        get activeElement() {
          return activeElement;
        },
        hasFocus: () => windowFocused,
        addEventListener: (t, l) => docTarget.addEventListener(t, l),
        removeEventListener: (t, l) => docTarget.removeEventListener(t, l),
      },
      window: {
        addEventListener: (t, l) => winTarget.addEventListener(t, l),
        removeEventListener: (t, l) => winTarget.removeEventListener(t, l),
      },
    },
    (focused) => seen.push(focused),
  );

  assert.deepEqual(seen, [true]);

  activeElement = input;
  docTarget.dispatch("focusout", { target: textarea, relatedTarget: input });
  docTarget.dispatch("focusin", { target: input, relatedTarget: textarea });
  assert.deepEqual(seen, [true]);

  activeElement = button;
  docTarget.dispatch("focusout", { target: input, relatedTarget: button });
  docTarget.dispatch("focusin", { target: button, relatedTarget: input });
  assert.deepEqual(seen, [true, false]);

  activeElement = textarea;
  docTarget.dispatch("focusin", { target: textarea, relatedTarget: button });
  assert.deepEqual(seen, [true, false, true]);

  windowFocused = false;
  winTarget.dispatch("blur");
  assert.deepEqual(seen, [true, false, true, false]);

  windowFocused = true;
  winTarget.dispatch("focus");
  assert.deepEqual(seen, [true, false, true, false, true]);

  stop();
  assert.deepEqual(seen, [true, false, true, false, true, false]);
  docTarget.dispatch("focusin", { target: textarea });
  assert.deepEqual(seen, [true, false, true, false, true, false]);
});
