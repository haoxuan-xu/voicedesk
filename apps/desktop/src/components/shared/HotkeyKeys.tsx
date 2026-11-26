import { useTranslation } from "react-i18next";
import { useDictation } from "@/hooks/useDictation";
import {
  isModifierName,
  mainKeyTranslation,
  modifierKeyTranslation,
} from "@/lib/platformCapabilities";
import type { Hotkey } from "@/services/dictation";
import { Keys } from "./Keys";

export function HotkeyKeys({
  hotkey,
  variant = "default",
  size = "sm",
}: {
  hotkey: Pick<Hotkey, "modifiers" | "key">;
  variant?: "default" | "chip";
  size?: "sm" | "lg";
}) {
  const { t } = useTranslation();
  const { capabilities } = useDictation().state;
  const keys = hotkey.modifiers.map((modifier) =>
    isModifierName(modifier) ? t(modifierKeyTranslation(modifier, capabilities)) : modifier,
  );
  if (hotkey.key) {
    const namedKey = mainKeyTranslation(hotkey.key);
    keys.push(
      namedKey
        ? t(namedKey)
        : hotkey.key.length === 1 || /^f\d+$/i.test(hotkey.key)
          ? hotkey.key.toUpperCase()
          : hotkey.key,
    );
  }
  return <Keys keys={keys} variant={variant} size={size} />;
}
