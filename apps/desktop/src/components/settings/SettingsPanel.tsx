import { useEffect, useRef, type ComponentType } from "react";
import type { IconSvgElement } from "@hugeicons/react";
import {
  AiAudioIcon,
  InformationCircleIcon,
  Mic01Icon,
  Settings01Icon,
  SlidersHorizontalIcon,
  SparklesIcon,
} from "@hugeicons/core-free-icons";
import { motion } from "motion/react";
import { useTranslation } from "react-i18next";
import { Deferred } from "@/components/shared/Deferred";
import { FloatingPanel } from "@/components/shared/FloatingPanel";
import { NavItem } from "@/components/shared/NavItem";
import { ScrollArea } from "@/components/ui/scroll-area";
import { QUICK } from "@/lib/motion";
import {
  SETTINGS_SECTIONS,
  type SettingsSection,
  type SettingsTarget,
} from "@/lib/settingsSections";
import { useSettings, type SettingsPanelModel } from "@/hooks/useSettings";
import { About } from "./About";
import { Advanced } from "./Advanced";
import { Dictation } from "./Dictation";
import { DictationModelsSection } from "./DictationModelsSection";
import { General } from "./General";
import { SmartProcessing } from "./SmartProcessing";

const SECTION_CONFIG: Record<
  SettingsSection,
  { icon: IconSvgElement; Content: ComponentType<SettingsPanelModel> }
> = {
  general: { icon: Settings01Icon, Content: General },
  dictation: { icon: Mic01Icon, Content: Dictation },
  speech: { icon: AiAudioIcon, Content: DictationModelsSection },
  llm: { icon: SparklesIcon, Content: SmartProcessing },
  advanced: { icon: SlidersHorizontalIcon, Content: Advanced },
  about: { icon: InformationCircleIcon, Content: About },
};

const SECTIONS = SETTINGS_SECTIONS.map((id) => ({ id, ...SECTION_CONFIG[id] }));

export function SettingsPanel({
  open,
  onOpenChange,
  navigationRequest = null,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  navigationRequest?: (SettingsTarget & { token: number }) | null;
}) {
  const settings = useSettings();
  const { section, scrollToTopToken } = settings.state;
  const { navigateTo } = settings.actions;
  const { t } = useTranslation();
  const scrollAreaRef = useRef<HTMLDivElement>(null);
  const handledToken = useRef(0);
  const { Content } = SECTIONS.find(({ id }) => id === section) ?? SECTIONS[0];

  useEffect(() => {
    if (!navigationRequest || navigationRequest.token === handledToken.current) return;
    handledToken.current = navigationRequest.token;
    navigateTo(navigationRequest);
  }, [navigationRequest, navigateTo]);

  useEffect(() => {
    if (!open || scrollToTopToken === 0) return;
    const viewport = scrollAreaRef.current?.querySelector<HTMLElement>(
      '[data-slot="scroll-area-viewport"]',
    );
    if (viewport) viewport.scrollTop = 0;
  }, [open, scrollToTopToken]);

  return (
    <FloatingPanel
      open={open}
      onOpenChange={onOpenChange}
      title={t("settings.title")}
      closeLabel={t("settings.close")}
    >
      <nav
        aria-label={t("settings.title")}
        className="settings-sidebar flex w-44 shrink-0 flex-col gap-1 overflow-y-auto border-r border-foreground/6 p-3"
      >
        {SECTIONS.map(({ id, icon }) => (
          <NavItem
            key={id}
            icon={icon}
            label={t(`settings.sections.${id}`)}
            selected={section === id}
            onClick={() => settings.actions.selectSection(id)}
          />
        ))}
      </nav>
      <ScrollArea ref={scrollAreaRef} className="settings-content min-w-0 flex-1">
        <motion.section
          key={section}
          className="p-6 min-[1000px]:p-7"
          initial={{ opacity: 0, y: 4 }}
          animate={{ opacity: 1, y: 0 }}
          transition={QUICK}
        >
          <h2 className="sr-only">{t(`settings.sections.${section}`)}</h2>
          <div className="flex flex-col gap-6">
            {/* The panel pops in first; its controls are built a moment later, while it fades in. */}
            <Deferred>
              <Content {...settings} />
            </Deferred>
          </div>
        </motion.section>
      </ScrollArea>
    </FloatingPanel>
  );
}
