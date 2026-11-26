import { useState, type RefObject } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import { Add01Icon } from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { ROW } from "@/components/shared/RowList";
import { Button } from "@/components/ui/button";
import { Item } from "@/components/ui/item";
import { useDictation } from "@/hooks/useDictation";
import {
  groupLlmModelsBySource,
  LLM_SOURCE_TABS,
  partitionLocalLlmModels,
  type LlmSourceTab,
} from "@/lib/llmSections";
import { displayModelName } from "@/lib/models";
import { describeProblem } from "@/lib/problem";
import { cn } from "@/lib/utils";
import type { LlmModel } from "@/services/dictation";
import { Choice } from "./Choice";
import { CloudSecretDialog } from "./CloudSecretDialog";
import { CustomLlmDialog, type CustomLlmDialogMode } from "./CustomLlmDialog";
import { Group } from "./Group";
import { buildLlmModelRows, buildRemotePresetRows } from "./llmModelRows";
import { ModelCatalogList, type ModelCatalogSection } from "./ModelCatalogList";
import { Row } from "./Row";

export function LlmModelList({ sectionRef }: { sectionRef?: RefObject<HTMLDivElement | null> }) {
  const { t } = useTranslation();
  const { state, actions } = useDictation();
  const [sourceTab, setSourceTab] = useState<LlmSourceTab>("local");
  const [customDialog, setCustomDialog] = useState<CustomLlmDialogMode>(null);
  const [editingSecret, setEditingSecret] = useState<LlmModel | null>(null);

  const fail = (error: unknown) => toast.error(describeProblem(error));

  const installLocalLlm = (model: LlmModel) => {
    actions
      .install(model.id)
      .then((installed) => {
        if (installed.state === "installed") {
          toast.success(t("settings.models.installed", { name: displayModelName(model, t) }));
        }
      })
      .catch(fail);
  };

  const buildRows = (models: readonly LlmModel[]) =>
    buildLlmModelRows({
      models,
      settings: state.settings,
      progressById: state.progress,
      importingById: state.importing,
      t,
      onInstallLocal: installLocalLlm,
      onPauseInstall: (modelId) => {
        actions.pauseInstall(modelId).catch(fail);
      },
      onCancelInstall: (modelId) => {
        actions.discardDownload(modelId).catch(fail);
      },
      onDiscardDownload: (modelId) => {
        actions.discardDownload(modelId).catch(fail);
      },
      onRemoveLocal: (model, name) => {
        actions
          .remove(model.id)
          .then(() => toast.success(t("settings.models.inlineDelete.deleted", { name })))
          .catch(fail);
      },
      onEditCustom: (model) => setCustomDialog({ kind: "edit", model }),
      onDeleteCustom: (model) => {
        actions
          .deleteCustomLlm(model.id)
          .then((removed) => {
            if (removed) {
              toast.success(t("settings.models.llm.custom.deleted", { name: model.name }));
            }
          })
          .catch(fail);
      },
      onEditSecret: (model) => setEditingSecret(model),
      onRemoveSecret: (model) => {
        actions
          .removeCloudSecret(model)
          .then((removed) => {
            if (removed) {
              toast.success(t("settings.models.secret.removed", { name: model.name }));
            }
          })
          .catch(fail);
      },
    });

  const grouped = groupLlmModelsBySource(state.llmModels);
  const localPartitions = partitionLocalLlmModels({
    models: state.llmModelsLoaded ? grouped.local : [],
    progressById: state.progress,
    importingById: state.importing,
  });
  const localSections: ModelCatalogSection[] = [
    {
      id: "llm-local-installed",
      title: t("settings.models.localSections.onThisComputer"),
      rows: buildRows(localPartitions.onThisComputer),
    },
    {
      id: "llm-local-available",
      title: t("settings.models.localSections.available"),
      rows: buildRows(localPartitions.available),
    },
  ];

  const remoteConfiguredModels = state.llmModelsLoaded ? grouped.remote : [];
  const remoteSections: ModelCatalogSection[] = [
    {
      id: "llm-remote-configured",
      title: t("settings.models.llm.library.configured"),
      rows: buildRows(remoteConfiguredModels),
    },
    {
      id: "llm-remote-presets",
      title: t("settings.models.llm.library.presets"),
      rows: buildRemotePresetRows({
        presets: state.llmPresets,
        configuredModels: remoteConfiguredModels,
        t,
        onConfigurePreset: (preset) => setCustomDialog({ kind: "create", preset }),
      }),
    },
  ];

  const systemRows = buildRows(state.llmModelsLoaded ? grouped.system : []);
  const activeSourceTitle = t(`settings.models.llm.sources.${sourceTab}`);

  return (
    <div ref={sectionRef} id="smart-processing-models" className="flex flex-col gap-6">
      <Group title={t("settings.groups.languageModels")}>
        <Row
          key="llm:source"
          title={t("settings.models.llm.library.sourceLabel")}
          description={t("settings.models.llm.library.sourceDescription")}
        >
          <Choice<LlmSourceTab>
            label={t("settings.models.llm.library.sourceLabel")}
            value={sourceTab}
            options={LLM_SOURCE_TABS.map((tab) => ({
              value: tab,
              label: t(`settings.models.llm.sources.${tab}`),
              description: t(`settings.models.llm.sourceDescriptions.${tab}`),
            }))}
            onValueChange={setSourceTab}
          />
        </Row>
      </Group>

      {/* Kept as one persistent card and row key so switching sources updates content in place. */}
      <Group
        title={activeSourceTitle}
        action={
          sourceTab === "remote" ? (
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => setCustomDialog({ kind: "create" })}
            >
              <HugeiconsIcon icon={Add01Icon} strokeWidth={1.6} data-icon="inline-start" />
              {t("settings.models.llm.custom.addButton")}
            </Button>
          ) : undefined
        }
      >
        <Item key="llm:catalog-content" size="sm" className={cn(ROW, "block min-h-44 p-0")}>
          {sourceTab === "local" && (
            <ModelCatalogList
              embedded
              sections={localSections}
              maxHeightClass="settings-list-scroll"
              emptyText={
                state.llmModelsLoaded
                  ? t("settings.models.llm.emptyBySource.local")
                  : t("settings.correction.model.loading")
              }
            />
          )}
          {sourceTab === "remote" && (
            <ModelCatalogList
              embedded
              sections={remoteSections}
              maxHeightClass="settings-list-scroll"
              searchPlaceholder={t("settings.models.cloudProvider.searchPlaceholder")}
              noMatchText={t("settings.models.cloudProvider.noSearchResults")}
              emptyText={
                state.llmModelsLoaded
                  ? t("settings.models.llm.emptyBySource.remote")
                  : t("settings.correction.model.loading")
              }
            />
          )}
          {sourceTab === "system" && (
            <ModelCatalogList
              embedded
              rows={systemRows}
              searchable={false}
              emptyText={
                state.llmModelsLoaded
                  ? t("settings.models.llm.emptyBySource.system")
                  : t("settings.correction.model.loading")
              }
            />
          )}
        </Item>
      </Group>

      <CustomLlmDialog
        dialog={customDialog}
        presets={state.llmPresets}
        onDismiss={() => setCustomDialog(null)}
        onSave={actions.saveCustomLlm}
        onTest={actions.testLlmConnection}
        onCancelTest={actions.cancelLlmConnectionTest}
      />
      <CloudSecretDialog
        model={editingSecret}
        onDismiss={() => setEditingSecret(null)}
        onSave={actions.saveCloudSecret}
      />
    </div>
  );
}
