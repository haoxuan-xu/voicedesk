import { useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import { Cancel01Icon, Search01Icon } from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { IconButton } from "@/components/shared/IconButton";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { InputGroup, InputGroupAddon, InputGroupInput } from "@/components/ui/input-group";
import { languageName, secondaryLanguageName } from "@/lib/languageName";

export function ChosenLanguages({
  chosen,
  name,
  onChange,
  onAdd,
}: {
  chosen: readonly string[];
  name: (tag: string) => string;
  onChange: (chosen: string[]) => void;
  onAdd: () => void;
}) {
  const { t } = useTranslation();

  return (
    <div className="flex h-60 flex-col gap-3">
      <div className="flex justify-end">
        <Button variant="outline" size="sm" onClick={onAdd}>
          {t("settings.dictation.languages.add")}
        </Button>
      </div>
      {/* Takes the rest of the height however many are chosen, and scrolls within. */}
      <ul className="min-h-0 flex-1 overflow-y-auto rounded-xl bg-muted/60">
        {chosen.map((tag) => (
          <li
            key={tag}
            className="relative flex h-10 items-center gap-2 pr-1 pl-4 text-sm before:absolute before:inset-x-4 before:top-0 before:h-px before:bg-foreground/6 first:before:hidden"
          >
            <span className="min-w-0 flex-1 truncate">{name(tag)}</span>
            {/* The last language cannot go: dictation needs one. */}
            <IconButton
              icon={Cancel01Icon}
              label={t("settings.dictation.languages.remove")}
              size="icon-sm"
              disabled={chosen.length === 1}
              onClick={() => onChange(chosen.filter((each) => each !== tag))}
            />
          </li>
        ))}
      </ul>
    </div>
  );
}

export function AddLanguages({
  languages,
  name,
  picked,
  onPickedChange,
}: {
  languages: readonly string[];
  name: (tag: string) => string;
  picked: readonly string[];
  onPickedChange: (picked: string[]) => void;
}) {
  const { t, i18n } = useTranslation();
  const [query, setQuery] = useState("");
  const wanted = query.trim().toLowerCase();
  const names = (tag: string) => [name(tag), languageName(tag, tag), languageName(tag, "en"), tag];
  const shown = [...languages]
    .filter((tag) => names(tag).some((text) => text.toLowerCase().includes(wanted)))
    .sort((a, b) => name(a).localeCompare(name(b), i18n.language));
  const toggle = (tag: string) =>
    onPickedChange(picked.includes(tag) ? picked.filter((each) => each !== tag) : [...picked, tag]);

  return (
    <div className="flex h-60 flex-col gap-3">
      <InputGroup className="h-9 shrink-0">
        <InputGroupAddon>
          <HugeiconsIcon icon={Search01Icon} strokeWidth={1.5} />
        </InputGroupAddon>
        <InputGroupInput
          autoFocus
          aria-label={t("settings.dictation.languages.search")}
          placeholder={t("settings.dictation.languages.search")}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
      </InputGroup>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {shown.length === 0 ? (
          <p className="py-6 text-center text-sm text-muted-foreground">
            {t("settings.dictation.languages.noMatch")}
          </p>
        ) : (
          <ul className="flex flex-col">
            {shown.map((tag) => (
              <li key={tag}>
                {/* The row is the control and the box only shows its state: a label around
                    the box would hand the click to it a second time and undo it. */}
                <div
                  role="checkbox"
                  aria-checked={picked.includes(tag)}
                  tabIndex={0}
                  onClick={() => toggle(tag)}
                  onKeyDown={(event) => {
                    if (event.key === " " || event.key === "Enter") {
                      event.preventDefault();
                      toggle(tag);
                    }
                  }}
                  className="flex h-9 cursor-default items-center gap-3 px-1 text-sm outline-none"
                >
                  <Checkbox
                    checked={picked.includes(tag)}
                    tabIndex={-1}
                    aria-hidden
                    className="pointer-events-none"
                  />
                  <span>{name(tag)}</span>
                  <span lang="en" className="text-muted-foreground">
                    {secondaryLanguageName(tag, i18n.language)}
                  </span>
                </div>
              </li>
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}
