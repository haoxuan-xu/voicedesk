import { HugeiconsIcon } from "@hugeicons/react";
import { InformationCircleIcon } from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { languageName } from "@/lib/languageName";
import type { ModelLanguageIssue } from "@/lib/models";

export function ModelCompatibilityNotice({
  modelName,
  issue,
}: {
  modelName: string;
  issue: ModelLanguageIssue;
}) {
  const { t, i18n } = useTranslation();

  let message: string;
  switch (issue.kind) {
    case "unsupportedLanguages": {
      const separator = t("settings.dictation.languages.separator");
      const languages = issue.languages
        .map((tag) => languageName(tag, i18n.language))
        .join(separator);
      message = t("settings.models.compatibility.unsupportedLanguages", {
        model: modelName,
        languages,
      });
      break;
    }
    case "tooManyLanguages":
      message = t("settings.models.compatibility.tooManyLanguages", {
        model: modelName,
        max: issue.max,
      });
      break;
    case "unsupportedCombination":
      message = t("settings.models.compatibility.unsupportedCombination", { model: modelName });
      break;
  }

  return (
    <p
      role="status"
      className="compatibility-notice flex items-center gap-2 rounded-xl px-3 py-2 text-[13px] leading-[18px]"
    >
      <HugeiconsIcon icon={InformationCircleIcon} strokeWidth={1.6} className="size-4 shrink-0" />
      <span>{message}</span>
    </p>
  );
}
