import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Row } from "@/components/settings/Row";
import { MessageDialog } from "@/components/shared/MessageDialog";
import { ROW } from "@/components/shared/RowList";
import { Button } from "@/components/ui/button";
import { Item, ItemActions, ItemContent, ItemDescription, ItemTitle } from "@/components/ui/item";
import { useDictation } from "@/hooks/useDictation";
import { languageName } from "@/lib/languageName";
import { checkModelLanguages, resolveActiveAsrSelection } from "@/lib/models";
import { describeProblem } from "@/lib/problem";
import { cn } from "@/lib/utils";
import { AddLanguages, ChosenLanguages } from "./LanguageEditor";
import { ModelCompatibilityNotice } from "./ModelCompatibilityNotice";

export function DictationLanguages() {
  const { t, i18n } = useTranslation();
  const { state, actions, languagesNamed } = useDictation();
  const saved = state.settings?.languages ?? [];
  const [draft, setDraft] = useState<string[] | null>(null);
  const [picked, setPicked] = useState<string[] | null>(null);
  const name = (tag: string) => languageName(tag, i18n.language);
  const languages = [
    ...new Set([
      ...state.models.flatMap((model) => model.languages),
      ...state.cloudAsrProviders.flatMap((provider) => provider.languages),
    ]),
  ];
  const activeSelection = resolveActiveAsrSelection(
    state.settings,
    state.models,
    state.cloudAsrProviders,
    t,
  );
  const savedIssue = checkModelLanguages(activeSelection, saved);
  const preview = draft ? (picked ? [...draft, ...picked] : draft) : [];
  const draftIssue = draft ? checkModelLanguages(activeSelection, preview) : null;
  const names = saved
    .slice(0, languagesNamed)
    .map(name)
    .join(t("settings.dictation.languages.separator"));
  const summary =
    saved.length === 0
      ? t("settings.dictation.languages.none")
      : saved.length > languagesNamed
        ? t("settings.dictation.languages.summary", { names, count: saved.length })
        : names;

  const open = () => {
    setDraft([...saved]);
    setPicked(saved.length === 0 ? [] : null);
  };
  const close = () => {
    setDraft(null);
    setPicked(null);
  };
  const save = (languages: string[]) =>
    actions
      .setLanguages(languages)
      .then(close)
      .catch((error: unknown) => toast.error(describeProblem(error)));
  const add = () => {
    if (!draft || !picked) return;
    const next = [...draft, ...picked];
    if (draft.length === 0) void save(next);
    else {
      setDraft(next);
      setPicked(null);
    }
  };

  return (
    <>
      {savedIssue && activeSelection ? (
        <Item size="sm" className={cn(ROW, "flex-col items-stretch justify-center gap-2.5 py-2.5")}>
          <div className="flex items-center justify-between gap-3.5">
            <ItemContent className="gap-0.5">
              <ItemTitle className="font-normal">
                {t("settings.dictation.languages.title")}
              </ItemTitle>
              <ItemDescription className="text-[13px] leading-[18px]">{summary}</ItemDescription>
            </ItemContent>
            <ItemActions>
              <Button variant="outline" size="sm" onClick={open}>
                {t("settings.dictation.languages.edit")}
              </Button>
            </ItemActions>
          </div>
          <ModelCompatibilityNotice modelName={activeSelection.name} issue={savedIssue} />
        </Item>
      ) : (
        <Row title={t("settings.dictation.languages.title")} description={summary}>
          <Button variant="outline" size="sm" onClick={open}>
            {t("settings.dictation.languages.edit")}
          </Button>
        </Row>
      )}
      <MessageDialog
        open={draft !== null}
        onDismiss={close}
        title={
          picked ? t("settings.dictation.languages.add") : t("settings.dictation.languages.title")
        }
        description={
          picked
            ? t("settings.dictation.languages.addHint")
            : t("settings.dictation.languages.dialog")
        }
        actions={
          picked ? (
            <>
              <Button variant="outline" onClick={draft?.length ? () => setPicked(null) : close}>
                {t("settings.dictation.languages.cancel")}
              </Button>
              <Button disabled={picked.length === 0} onClick={add}>
                {t("settings.dictation.languages.addAction")}
              </Button>
            </>
          ) : (
            <>
              <Button variant="outline" onClick={close}>
                {t("settings.dictation.languages.cancel")}
              </Button>
              <Button onClick={() => draft && void save(draft)}>
                {t("settings.dictation.languages.done")}
              </Button>
            </>
          )
        }
      >
        {draft && (
          <div className="flex flex-col gap-3">
            {picked ? (
              <AddLanguages
                languages={languages.filter((tag) => !draft.includes(tag))}
                name={name}
                picked={picked}
                onPickedChange={setPicked}
              />
            ) : (
              <ChosenLanguages
                chosen={draft}
                name={name}
                onChange={setDraft}
                onAdd={() => setPicked([])}
              />
            )}
            {draftIssue && activeSelection && (
              <ModelCompatibilityNotice modelName={activeSelection.name} issue={draftIssue} />
            )}
          </div>
        )}
      </MessageDialog>
    </>
  );
}
