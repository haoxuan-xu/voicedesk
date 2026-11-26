import { Fragment } from "react";
import { useTranslation } from "react-i18next";
import { HotkeyKeys } from "@/components/shared/HotkeyKeys";
import { MessageDialog } from "@/components/shared/MessageDialog";
import { Button } from "@/components/ui/button";
import type { RecordedShortcut } from "@/lib/hotkeyRecorder";
import type { ShortcutPreset } from "@/lib/hotkeyRecorderSession";
import {
  isModifierName,
  mainKeyTranslation,
  modifierKeyTranslation,
  type PlatformCapabilities,
} from "@/lib/platformCapabilities";

function PresetLabel({
  preset,
  capabilities,
}: {
  preset: ShortcutPreset;
  capabilities: PlatformCapabilities;
}) {
  const { t } = useTranslation();
  const tokens = preset.shortcut.modifiers.map((modifier) => (
    <span key={modifier}>
      {isModifierName(modifier) ? t(modifierKeyTranslation(modifier, capabilities)) : modifier}
    </span>
  ));

  if (preset.shortcut.key) {
    const namedKey = mainKeyTranslation(preset.shortcut.key);
    const label = namedKey
      ? t(namedKey)
      : preset.shortcut.key.length === 1 || /^f\d+$/i.test(preset.shortcut.key)
        ? preset.shortcut.key.toUpperCase()
        : preset.shortcut.key;
    tokens.push(<span key={`key:${preset.shortcut.key}`}>{label}</span>);
  }

  return (
    <span className="inline-flex items-center gap-1">
      {tokens.map((token, index) => (
        <Fragment key={index}>
          {index > 0 && <span className="text-muted-foreground">+</span>}
          {token}
        </Fragment>
      ))}
    </span>
  );
}

export function ShortcutCaptureDialog({
  open,
  actionLabel,
  previewModifiers,
  draft,
  presets,
  capabilities,
  canReset,
  canSave,
  onSelectPreset,
  onReset,
  onCancel,
  onSave,
}: {
  open: boolean;
  actionLabel: string;
  previewModifiers: string[];
  draft: RecordedShortcut | null;
  presets: readonly ShortcutPreset[];
  capabilities: PlatformCapabilities;
  canReset: boolean;
  canSave: boolean;
  onSelectPreset: (shortcut: RecordedShortcut) => void;
  onReset: () => void;
  onCancel: () => void;
  onSave: () => void;
}) {
  const { t } = useTranslation();

  return (
    <MessageDialog
      open={open}
      onDismiss={onCancel}
      title={t("settings.shortcuts.recorder.title", { action: actionLabel })}
      description={t("settings.shortcuts.recorder.description")}
      className="w-[min(30rem,calc(100%-3rem))]"
    >
      <div className="flex flex-col gap-4">
        <div
          role="status"
          aria-live="polite"
          className="hotkey-dialog-well flex min-h-28 items-center justify-center rounded-xl px-5 py-4"
        >
          {previewModifiers.length > 0 ? (
            <HotkeyKeys
              hotkey={{ modifiers: previewModifiers, key: null }}
              variant="chip"
              size="lg"
            />
          ) : draft ? (
            <HotkeyKeys hotkey={draft} variant="chip" size="lg" />
          ) : (
            <span className="inline-flex items-center gap-2 text-[13.5px] text-muted-foreground">
              <span aria-hidden className="size-2 animate-pulse rounded-full bg-primary" />
              {t("settings.shortcuts.recorder.pressNew")}
            </span>
          )}
        </div>

        {presets.length > 0 && (
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-[13px] text-muted-foreground">
              {t("settings.shortcuts.recorder.quickPick")}
            </span>
            {presets.map((preset) => (
              <Button
                key={preset.id}
                type="button"
                variant="outline"
                size="sm"
                onClick={() => onSelectPreset(preset.shortcut)}
              >
                <PresetLabel preset={preset} capabilities={capabilities} />
              </Button>
            ))}
          </div>
        )}

        <div className="flex items-center justify-between gap-3 border-t border-foreground/8 pt-4">
          <Button
            type="button"
            variant="secondary"
            size="sm"
            disabled={!canReset}
            onClick={onReset}
          >
            {t("settings.shortcuts.recorder.reset")}
          </Button>
          <div className="flex items-center gap-2">
            <Button type="button" variant="outline" size="sm" onClick={onCancel}>
              {t("settings.shortcuts.recorder.cancel")}
            </Button>
            <Button type="button" size="sm" disabled={!canSave} onClick={onSave}>
              {t("settings.shortcuts.recorder.save")}
            </Button>
          </div>
        </div>
      </div>
    </MessageDialog>
  );
}
