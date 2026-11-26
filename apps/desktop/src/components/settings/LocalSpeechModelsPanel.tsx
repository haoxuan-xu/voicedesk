import { useTranslation } from "react-i18next";
import { partitionLocalSpeechModels } from "@/lib/localSpeechSections";
import { modelKind } from "@/lib/models";
import type { Model, ModelProgress } from "@/services/dictation";
import { buildLocalSpeechRows } from "./dictationModelRows";
import {
  ModelCatalogList,
  type ModelCatalogRow,
  type ModelCatalogSection,
} from "./ModelCatalogList";

export function LocalSpeechModelsPanel({
  models,
  chosenId,
  hasSettings,
  userLanguages,
  progressById,
  importingById,
  onActivate,
  onDownload,
  onPause,
  onCancel,
  onDiscard,
  onDelete,
}: {
  models: readonly Model[];
  chosenId: string | null;
  hasSettings: boolean;
  userLanguages: readonly string[];
  progressById: Readonly<Record<string, ModelProgress>>;
  importingById: Readonly<Record<string, boolean>>;
  onActivate: (model: Model) => void;
  onDownload: (model: Model) => void;
  onPause: (modelId: string) => void;
  onCancel: (modelId: string) => void;
  onDiscard: (modelId: string) => void;
  onDelete: (model: Model) => void;
}) {
  const { t } = useTranslation();
  const localModels = models.filter((model) => modelKind(model) === "local");
  const partitions = partitionLocalSpeechModels({
    models: localModels,
    chosenId,
    userLanguages,
    progressById,
    importingById,
  });

  const buildRowsFor = (list: readonly Model[], dimmed = false): ModelCatalogRow[] => {
    const rows = buildLocalSpeechRows({
      models: list,
      chosenId,
      hasSettings,
      progressById,
      importingById,
      t,
      onActivate,
      onDownload,
      onPause,
      onCancel,
      onDiscard,
      onDelete,
    });
    return dimmed ? rows.map((row) => ({ ...row, dimmed: true })) : rows;
  };

  const sections: ModelCatalogSection[] = [
    {
      id: "on-this-computer",
      title: t("settings.models.localSections.onThisComputer"),
      rows: buildRowsFor(partitions.onThisComputer),
    },
    {
      id: "matching-languages",
      title:
        userLanguages.length > 0
          ? t("settings.models.localSections.matchingLanguages")
          : t("settings.models.localSections.available"),
      rows: buildRowsFor(partitions.matchingLanguages),
    },
    {
      id: "partial-languages",
      title: t("settings.models.localSections.partialLanguages"),
      rows: buildRowsFor(partitions.partialLanguages, true),
    },
  ];

  return (
    <ModelCatalogList
      embedded
      sections={sections}
      maxHeightClass="settings-list-scroll-tall"
      emptyText={t("settings.models.emptyEngine.local")}
    />
  );
}
