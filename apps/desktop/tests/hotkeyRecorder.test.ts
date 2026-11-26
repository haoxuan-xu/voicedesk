import assert from "node:assert/strict";
import { test } from "node:test";
import {
  applyRecordedShortcut,
  initialRecorderState,
  mainKeyFromKeyInput,
  modifierFromKeyInput,
  recorderKeyDown,
  recorderKeyUp,
  recorderMouseButton,
  recorderNativeKeyEvent,
  sortModifiers,
  validateRecordedShortcut,
  type NativeKeyCaptureEvent,
  type RecordedKeyInput,
} from "../src/lib/hotkeyRecorder.ts";
import {
  EMPTY_SHORTCUT_CAPABILITIES,
  FULL_SHORTCUT_CAPABILITIES,
  type PlatformCapabilities,
} from "../src/lib/platformCapabilities.ts";
import type { Hotkey } from "../src/services/dictation.ts";

const MACOS: PlatformCapabilities = {
  platform: "macos",
  conflictDetection: true,
  globeKey: true,
  requiredPermissions: ["microphone", "accessibility"],
  shortcutPermission: "accessibility",
  shortcuts: FULL_SHORTCUT_CAPABILITIES,
  backgroundClipboard: true,
  pasteShortcuts: ["standard"],
  systemSpeechAssets: true,
};

const WINDOWS: PlatformCapabilities = {
  platform: "windows",
  conflictDetection: false,
  globeKey: false,
  requiredPermissions: ["microphone"],
  shortcutPermission: null,
  shortcuts: FULL_SHORTCUT_CAPABILITIES,
  backgroundClipboard: true,
  pasteShortcuts: ["standard", "ctrl-shift-v", "shift-insert"],
  systemSpeechAssets: false,
};

const LINUX_X11: PlatformCapabilities = {
  platform: "linux",
  conflictDetection: false,
  globeKey: false,
  requiredPermissions: [],
  shortcutPermission: null,
  shortcuts: FULL_SHORTCUT_CAPABILITIES,
  backgroundClipboard: true,
  pasteShortcuts: ["standard", "ctrl-shift-v", "shift-insert"],
  systemSpeechAssets: false,
};

const LINUX_WAYLAND: PlatformCapabilities = {
  platform: "linux",
  conflictDetection: false,
  globeKey: false,
  requiredPermissions: [],
  shortcutPermission: null,
  shortcuts: EMPTY_SHORTCUT_CAPABILITIES,
  backgroundClipboard: true,
  pasteShortcuts: ["standard", "ctrl-shift-v", "shift-insert"],
  systemSpeechAssets: false,
};

function keyEvent(overrides: Partial<RecordedKeyInput>): RecordedKeyInput {
  return {
    code: "",
    key: "",
    location: 0,
    repeat: false,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    metaKey: false,
    ...overrides,
  };
}

test("maps physical DOM key codes and fallback modifier locations cleanly", () => {
  assert.equal(
    modifierFromKeyInput({ code: "ControlLeft", key: "Control", location: 1 }),
    "left-control",
  );
  assert.equal(
    modifierFromKeyInput({ code: "ControlRight", key: "Control", location: 2 }),
    "right-control",
  );
  assert.equal(modifierFromKeyInput({ code: "MetaLeft", key: "Meta", location: 1 }), "left-meta");
  assert.equal(modifierFromKeyInput({ code: "OSRight", key: "OS", location: 2 }), "right-meta");
  assert.equal(modifierFromKeyInput({ code: "", key: "Alt", location: 2 }), "right-alt");
  assert.equal(
    modifierFromKeyInput({ code: "CapsLock", key: "CapsLock", location: 0 }),
    "caps-lock",
  );
  assert.equal(modifierFromKeyInput({ code: "Fn", key: "Fn", location: 0 }), "fn");

  assert.equal(mainKeyFromKeyInput({ code: "Space" }), "space");
  assert.equal(mainKeyFromKeyInput({ code: "Enter" }), "return");
  assert.equal(mainKeyFromKeyInput({ code: "KeyD" }), "d");
  assert.equal(mainKeyFromKeyInput({ code: "Digit7" }), "7");
  assert.equal(mainKeyFromKeyInput({ code: "F13" }), "f13");
  assert.equal(mainKeyFromKeyInput({ code: "ArrowUp" }), "ArrowUp");
  assert.equal(mainKeyFromKeyInput({ code: "AudioVolumeUp" }), null);

  assert.deepEqual(sortModifiers(["left-meta", "left-control", "left-meta"]), [
    "left-control",
    "left-meta",
  ]);
});

test("records multi-modifier chords in either press and release order", () => {
  for (const caps of [MACOS, WINDOWS, LINUX_X11]) {
    let state = initialRecorderState();
    let step = recorderKeyDown(
      state,
      keyEvent({ code: "ControlLeft", key: "Control", ctrlKey: true }),
      caps,
    );
    assert.equal(step.kind, "continue");
    state = step.state;
    assert.deepEqual(state.recordedModifiers, ["left-control"]);

    step = recorderKeyDown(
      state,
      keyEvent({ code: "MetaLeft", key: "Meta", ctrlKey: true, metaKey: true }),
      caps,
    );
    assert.equal(step.kind, "continue");
    state = step.state;
    assert.deepEqual(state.recordedModifiers, ["left-control", "left-meta"]);

    step = recorderKeyUp(
      state,
      keyEvent({ code: "ControlLeft", key: "Control", metaKey: true }),
      caps,
    );
    assert.equal(step.kind, "continue");
    state = step.state;
    assert.deepEqual(state.recordedModifiers, ["left-control", "left-meta"]);

    step = recorderKeyUp(state, keyEvent({ code: "MetaLeft", key: "Meta" }), caps);
    assert.deepEqual(step, {
      kind: "commit",
      shortcut: { modifiers: ["left-control", "left-meta"], key: null },
    });

    state = initialRecorderState();
    step = recorderKeyDown(state, keyEvent({ code: "MetaLeft", key: "Meta", metaKey: true }), caps);
    assert.equal(step.kind, "continue");
    state = step.state;
    step = recorderKeyDown(
      state,
      keyEvent({ code: "ControlLeft", key: "Control", ctrlKey: true, metaKey: true }),
      caps,
    );
    assert.equal(step.kind, "continue");
    state = step.state;
    step = recorderKeyUp(state, keyEvent({ code: "MetaLeft", key: "Meta", ctrlKey: true }), caps);
    assert.equal(step.kind, "continue");
    state = step.state;
    step = recorderKeyUp(state, keyEvent({ code: "ControlLeft", key: "Control" }), caps);
    assert.deepEqual(step, {
      kind: "commit",
      shortcut: { modifiers: ["left-control", "left-meta"], key: null },
    });
  }

  let state = initialRecorderState();
  let step = recorderKeyDown(
    state,
    keyEvent({ code: "ControlLeft", key: "Control", ctrlKey: true }),
    WINDOWS,
  );
  assert.equal(step.kind, "continue");
  state = step.state;
  step = recorderKeyDown(
    state,
    keyEvent({ code: "MetaLeft", key: "Meta", ctrlKey: true, metaKey: true }),
    WINDOWS,
  );
  assert.equal(step.kind, "continue");
  state = step.state;
  step = recorderKeyUp(
    state,
    keyEvent({ code: "ControlLeft", key: "Control", ctrlKey: false, metaKey: false }),
    WINDOWS,
  );
  assert.deepEqual(step, {
    kind: "commit",
    shortcut: { modifiers: ["left-control", "left-meta"], key: null },
  });
});

test("records single modifiers, main-key combinations, and cancels on bare Escape", () => {
  let state = initialRecorderState();
  let step = recorderKeyDown(
    state,
    keyEvent({ code: "ControlRight", key: "Control", ctrlKey: true }),
    WINDOWS,
  );
  assert.equal(step.kind, "continue");
  state = step.state;
  step = recorderKeyUp(state, keyEvent({ code: "ControlRight", key: "Control" }), WINDOWS);
  assert.deepEqual(step, {
    kind: "commit",
    shortcut: { modifiers: ["right-control"], key: null },
  });

  state = initialRecorderState();
  step = recorderKeyDown(
    state,
    keyEvent({ code: "ControlLeft", key: "Control", ctrlKey: true }),
    LINUX_WAYLAND,
  );
  assert.equal(step.kind, "continue");
  state = step.state;
  step = recorderKeyDown(
    state,
    keyEvent({ code: "AltLeft", key: "Alt", ctrlKey: true, altKey: true }),
    LINUX_WAYLAND,
  );
  assert.equal(step.kind, "continue");
  state = step.state;
  step = recorderKeyDown(
    state,
    keyEvent({ code: "Space", key: " ", ctrlKey: true, altKey: true }),
    LINUX_WAYLAND,
  );
  assert.deepEqual(step, {
    kind: "commit",
    shortcut: { modifiers: ["left-control", "left-alt"], key: "space" },
  });

  assert.deepEqual(
    recorderKeyDown(initialRecorderState(), keyEvent({ code: "Escape", key: "Escape" }), WINDOWS),
    { kind: "cancel" },
  );
  state = initialRecorderState();
  step = recorderKeyDown(
    state,
    keyEvent({ code: "ControlLeft", key: "Control", ctrlKey: true }),
    WINDOWS,
  );
  assert.equal(step.kind, "continue");
  step = recorderKeyDown(
    step.state,
    keyEvent({ code: "Escape", key: "Escape", ctrlKey: true }),
    WINDOWS,
  );
  assert.deepEqual(step, {
    kind: "commit",
    shortcut: { modifiers: ["left-control"], key: "escape" },
  });
});

test("rejects modifier-only shortcuts on Wayland and prevents rejected chords from committing on key up", () => {
  let state = initialRecorderState();
  let step = recorderKeyDown(
    state,
    keyEvent({ code: "ControlLeft", key: "Control", ctrlKey: true }),
    LINUX_WAYLAND,
  );
  assert.equal(step.kind, "continue");
  state = step.state;
  step = recorderKeyDown(
    state,
    keyEvent({ code: "MetaLeft", key: "Meta", ctrlKey: true, metaKey: true }),
    LINUX_WAYLAND,
  );
  assert.equal(step.kind, "continue");
  state = step.state;
  step = recorderKeyUp(
    state,
    keyEvent({ code: "MetaLeft", key: "Meta", ctrlKey: true }),
    LINUX_WAYLAND,
  );
  assert.equal(step.kind, "continue");
  state = step.state;
  step = recorderKeyUp(state, keyEvent({ code: "ControlLeft", key: "Control" }), LINUX_WAYLAND);
  assert.equal(step.kind, "reject");
  assert.equal(step.reason, "modifierOnlyUnsupported");

  state = initialRecorderState();
  step = recorderKeyDown(
    state,
    keyEvent({ code: "ShiftLeft", key: "Shift", shiftKey: true }),
    WINDOWS,
  );
  assert.equal(step.kind, "continue");
  state = step.state;
  step = recorderKeyDown(state, keyEvent({ code: "KeyA", key: "A", shiftKey: true }), WINDOWS);
  assert.equal(step.kind, "reject");
  assert.equal(step.reason, "needsNonShiftModifier");
  state = step.state;
  step = recorderKeyUp(state, keyEvent({ code: "ShiftLeft", key: "Shift" }), WINDOWS);
  assert.equal(step.kind, "continue");
  assert.deepEqual(step.state.recordedModifiers, []);
});

test("validates platform rules, mouse side buttons, and trigger mode fallback", () => {
  assert.deepEqual(
    validateRecordedShortcut({ modifiers: ["left-control", "caps-lock"], key: null }, WINDOWS),
    { ok: false, reason: "capsLockOnlyAlone" },
  );
  assert.deepEqual(
    validateRecordedShortcut({ modifiers: ["fn", "left-control"], key: null }, WINDOWS),
    { ok: false, reason: "fnUnsupported" },
  );
  assert.deepEqual(
    validateRecordedShortcut({ modifiers: ["fn", "left-control"], key: null }, MACOS),
    { ok: true },
  );
  assert.deepEqual(validateRecordedShortcut({ modifiers: ["fn"], key: "ArrowLeft" }, MACOS), {
    ok: false,
    reason: "fnReplacedKey",
  });
  assert.deepEqual(
    validateRecordedShortcut({ modifiers: ["left-control"], key: "Insert" }, MACOS),
    { ok: false, reason: "keyUnsupportedOnPlatform" },
  );
  assert.deepEqual(
    validateRecordedShortcut(
      { modifiers: ["left-control", "right-control"], key: "space" },
      LINUX_WAYLAND,
    ),
    { ok: false, reason: "duplicateModifierSide" },
  );

  assert.deepEqual(recorderMouseButton(initialRecorderState(), { button: 3 }, WINDOWS), {
    kind: "commit",
    shortcut: { modifiers: ["mouse-side-back"], key: null },
  });
  const waylandMouse = recorderMouseButton(initialRecorderState(), { button: 3 }, LINUX_WAYLAND);
  assert.equal(waylandMouse?.kind, "reject");
  assert.equal(waylandMouse?.reason, "mouseSideUnsupported");
  assert.equal(recorderMouseButton(initialRecorderState(), { button: 0 }, WINDOWS), null);

  const previous: Hotkey = {
    id: "dictate",
    modifiers: ["right-control"],
    key: null,
    triggerMode: "double-tap-toggle",
  };
  const next = applyRecordedShortcut(
    previous,
    { modifiers: ["left-control", "left-meta"], key: null },
    WINDOWS,
  );
  assert.deepEqual(next, {
    id: "dictate",
    modifiers: ["left-control", "left-meta"],
    key: null,
    triggerMode: "toggle-on-press",
  });

  const holdNext = applyRecordedShortcut(
    { ...previous, triggerMode: "hold-to-talk" },
    { modifiers: ["left-control", "left-meta"], key: null },
    WINDOWS,
  );
  assert.equal(holdNext.triggerMode, "hold-to-talk");
});

test("rejects lone left or right Shift while still allowing Shift in modifier chords and with function keys", () => {
  for (const caps of [MACOS, WINDOWS, LINUX_X11]) {
    for (const [code, location, modifier] of [
      ["ShiftLeft", 1, "left-shift"],
      ["ShiftRight", 2, "right-shift"],
    ] as const) {
      assert.deepEqual(validateRecordedShortcut({ modifiers: [modifier], key: null }, caps), {
        ok: false,
        reason: "shiftAloneUnsupported",
      });

      let state = initialRecorderState();
      let step = recorderKeyDown(
        state,
        keyEvent({ code, key: "Shift", location, shiftKey: true }),
        caps,
      );
      assert.equal(step.kind, "continue");
      state = step.state;
      step = recorderKeyUp(state, keyEvent({ code, key: "Shift", location }), caps);
      assert.deepEqual(step, {
        kind: "reject",
        reason: "shiftAloneUnsupported",
        state: initialRecorderState(),
      });
    }

    let state = initialRecorderState();
    let step = recorderKeyDown(
      state,
      keyEvent({ code: "ShiftLeft", key: "Shift", location: 1, shiftKey: true }),
      caps,
    );
    assert.equal(step.kind, "continue");
    state = step.state;
    step = recorderKeyDown(
      state,
      keyEvent({ code: "ControlLeft", key: "Control", location: 1, shiftKey: true, ctrlKey: true }),
      caps,
    );
    assert.equal(step.kind, "continue");
    state = step.state;
    step = recorderKeyUp(
      state,
      keyEvent({ code: "ControlLeft", key: "Control", location: 1, shiftKey: true }),
      caps,
    );
    assert.equal(step.kind, "continue");
    state = step.state;
    step = recorderKeyUp(state, keyEvent({ code: "ShiftLeft", key: "Shift", location: 1 }), caps);
    assert.deepEqual(step, {
      kind: "commit",
      shortcut: { modifiers: ["left-control", "left-shift"], key: null },
    });

    assert.deepEqual(validateRecordedShortcut({ modifiers: ["left-shift"], key: "f5" }, caps), {
      ok: true,
    });
  }

  assert.deepEqual(
    validateRecordedShortcut({ modifiers: ["fn", "left-shift"], key: null }, MACOS),
    { ok: true },
  );

  assert.deepEqual(
    validateRecordedShortcut({ modifiers: ["left-shift"], key: null }, LINUX_WAYLAND),
    { ok: false, reason: "modifierOnlyUnsupported" },
  );
});

test("recorderNativeKeyEvent converts native Fn, Fn chords, sided modifiers, Escape, and Caps Lock into shortcuts", () => {
  const stepSeq = (events: NativeKeyCaptureEvent[], caps: PlatformCapabilities) => {
    let state = initialRecorderState();
    let last = { kind: "continue", state } as ReturnType<typeof recorderNativeKeyEvent>;
    for (const event of events) {
      last = recorderNativeKeyEvent(state, event, caps);
      if (last.kind === "continue" || last.kind === "reject") {
        state = last.state;
      } else {
        return last;
      }
    }
    return last;
  };

  let state = initialRecorderState();
  let step = recorderNativeKeyEvent(
    state,
    { kind: "modifier", modifier: "fn", pressed: true, heldModifiers: ["fn"], repeat: false },
    MACOS,
  );
  assert.equal(step.kind, "continue");
  assert.deepEqual(step.state.recordedModifiers, ["fn"]);
  state = step.state;
  step = recorderNativeKeyEvent(
    state,
    { kind: "modifier", modifier: "fn", pressed: false, heldModifiers: [], repeat: false },
    MACOS,
  );
  assert.deepEqual(step, { kind: "commit", shortcut: { modifiers: ["fn"], key: null } });

  assert.deepEqual(
    stepSeq(
      [
        { kind: "modifier", modifier: "fn", pressed: true, heldModifiers: ["fn"], repeat: false },
        {
          kind: "modifier",
          modifier: "left-shift",
          pressed: true,
          heldModifiers: ["fn", "left-shift"],
          repeat: false,
        },
        {
          kind: "modifier",
          modifier: "fn",
          pressed: false,
          heldModifiers: ["left-shift"],
          repeat: false,
        },
        {
          kind: "modifier",
          modifier: "left-shift",
          pressed: false,
          heldModifiers: [],
          repeat: false,
        },
      ],
      MACOS,
    ),
    { kind: "commit", shortcut: { modifiers: ["fn", "left-shift"], key: null } },
  );

  assert.deepEqual(
    stepSeq(
      [
        { kind: "modifier", modifier: "fn", pressed: true, heldModifiers: ["fn"], repeat: false },
        { kind: "key", key: "space", pressed: true, heldModifiers: ["fn"], repeat: false },
      ],
      MACOS,
    ),
    { kind: "commit", shortcut: { modifiers: ["fn"], key: "space" } },
  );
  assert.deepEqual(
    stepSeq(
      [
        { kind: "modifier", modifier: "fn", pressed: true, heldModifiers: ["fn"], repeat: false },
        { kind: "key", key: "a", pressed: true, heldModifiers: ["fn"], repeat: false },
      ],
      MACOS,
    ),
    { kind: "commit", shortcut: { modifiers: ["fn"], key: "a" } },
  );

  state = initialRecorderState();
  step = recorderNativeKeyEvent(
    state,
    { kind: "modifier", modifier: "fn", pressed: true, heldModifiers: ["fn"], repeat: false },
    MACOS,
  );
  assert.equal(step.kind, "continue");
  step = recorderNativeKeyEvent(
    step.state,
    { kind: "key", key: "Backspace", pressed: true, heldModifiers: ["fn"], repeat: false },
    MACOS,
  );
  assert.equal(step.kind, "reject");
  assert.equal(step.reason, "fnReplacedKey");
  step = recorderNativeKeyEvent(
    step.state,
    { kind: "modifier", modifier: "fn", pressed: false, heldModifiers: [], repeat: false },
    MACOS,
  );
  assert.equal(step.kind, "continue");
  assert.deepEqual(step.state.recordedModifiers, []);

  for (const caps of [MACOS, WINDOWS, LINUX_X11]) {
    assert.deepEqual(
      stepSeq(
        [
          {
            kind: "modifier",
            modifier: "right-alt",
            pressed: true,
            heldModifiers: ["right-alt"],
            repeat: false,
          },
          {
            kind: "modifier",
            modifier: "right-alt",
            pressed: false,
            heldModifiers: [],
            repeat: false,
          },
        ],
        caps,
      ),
      { kind: "commit", shortcut: { modifiers: ["right-alt"], key: null } },
    );

    assert.deepEqual(
      stepSeq(
        [
          {
            kind: "modifier",
            modifier: "left-alt",
            pressed: true,
            heldModifiers: ["left-alt"],
            repeat: false,
          },
          { kind: "key", key: "space", pressed: true, heldModifiers: ["left-alt"], repeat: false },
        ],
        caps,
      ),
      { kind: "commit", shortcut: { modifiers: ["left-alt"], key: "space" } },
    );
    assert.deepEqual(
      stepSeq(
        [
          {
            kind: "modifier",
            modifier: "right-alt",
            pressed: true,
            heldModifiers: ["right-alt"],
            repeat: false,
          },
          {
            kind: "key",
            key: "space",
            pressed: true,
            heldModifiers: ["right-alt"],
            repeat: false,
          },
        ],
        caps,
      ),
      { kind: "commit", shortcut: { modifiers: ["right-alt"], key: "space" } },
    );
  }

  const capsCommit = stepSeq(
    [
      {
        kind: "modifier",
        modifier: "caps-lock",
        pressed: true,
        heldModifiers: ["caps-lock"],
        repeat: false,
      },
      {
        kind: "modifier",
        modifier: "caps-lock",
        pressed: false,
        heldModifiers: [],
        repeat: false,
      },
    ],
    MACOS,
  );
  assert.deepEqual(capsCommit, {
    kind: "commit",
    shortcut: { modifiers: ["caps-lock"], key: null },
  });
  const saved = applyRecordedShortcut(
    { id: "dictate", modifiers: ["fn"], key: null, triggerMode: "hold-to-talk" },
    capsCommit.shortcut,
    MACOS,
  );
  assert.deepEqual(saved, {
    id: "dictate",
    modifiers: ["caps-lock"],
    key: null,
    triggerMode: "toggle-on-press",
  });

  assert.equal(
    stepSeq(
      [
        {
          kind: "modifier",
          modifier: "left-control",
          pressed: true,
          heldModifiers: ["left-control"],
          repeat: false,
        },
        {
          kind: "modifier",
          modifier: "caps-lock",
          pressed: true,
          heldModifiers: ["left-control", "caps-lock"],
          repeat: false,
        },
        {
          kind: "modifier",
          modifier: "caps-lock",
          pressed: false,
          heldModifiers: ["left-control"],
          repeat: false,
        },
        {
          kind: "modifier",
          modifier: "left-control",
          pressed: false,
          heldModifiers: [],
          repeat: false,
        },
      ],
      MACOS,
    ).kind,
    "reject",
  );

  assert.deepEqual(
    recorderNativeKeyEvent(
      initialRecorderState(),
      { kind: "key", key: "escape", pressed: true, heldModifiers: [], repeat: false },
      MACOS,
    ),
    { kind: "cancel" },
  );
  assert.deepEqual(
    stepSeq(
      [
        {
          kind: "modifier",
          modifier: "left-control",
          pressed: true,
          heldModifiers: ["left-control"],
          repeat: false,
        },
        {
          kind: "key",
          key: "escape",
          pressed: true,
          heldModifiers: ["left-control"],
          repeat: false,
        },
      ],
      WINDOWS,
    ),
    { kind: "commit", shortcut: { modifiers: ["left-control"], key: "escape" } },
  );
  assert.deepEqual(recorderNativeKeyEvent(initialRecorderState(), { kind: "stopped" }, MACOS), {
    kind: "cancel",
  });
  for (const side of ["mouse-side-back", "mouse-side-forward"] as const) {
    assert.deepEqual(
      recorderNativeKeyEvent(
        initialRecorderState(),
        { kind: "modifier", modifier: side, pressed: true, heldModifiers: [side], repeat: false },
        MACOS,
      ),
      { kind: "continue", state: initialRecorderState() },
    );
  }
});
