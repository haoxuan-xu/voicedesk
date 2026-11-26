import {
  Suspense,
  lazy,
  useCallback,
  useEffect,
  useMemo,
  useState,
  useSyncExternalStore,
} from "react";
import { AnimatePresence, MotionConfig, motion } from "motion/react";
import { Sidebar, type PageId } from "@/components/layout/Sidebar";
import { MissingPermissions } from "@/components/dictation/MissingPermissions";
import { Notices } from "@/components/dictation/Notices";
import { Toaster } from "@/components/ui/sonner";
import { TooltipProvider } from "@/components/ui/tooltip";
import { useDictation } from "@/hooks/useDictation";
import { useOnboarding } from "@/hooks/useOnboarding";
import { trackEditableFocus } from "@/lib/editableFocus";
import { IS_MAC } from "@/lib/platform";
import type { SettingsTarget } from "@/lib/settingsSections";
import { subscribeSettings } from "@/services/settings";
import { getThemePreference } from "@/services/theme";
import {
  onEditAction,
  onNavigatePage,
  onOpenSettings,
  onSettingsToggle,
  setEditableFocused,
} from "@/services/window";
import "./App.css";

const Home = lazy(() => import("@/pages/Home").then((module) => ({ default: module.Home })));
const History = lazy(() =>
  import("@/pages/History").then((module) => ({ default: module.History })),
);
const Dictionary = lazy(() =>
  import("@/pages/Dictionary").then((module) => ({ default: module.Dictionary })),
);
const Onboarding = lazy(() =>
  import("@/components/onboarding/Onboarding").then((module) => ({ default: module.Onboarding })),
);
const SettingsPanel = lazy(() =>
  import("@/components/settings/SettingsPanel").then((module) => ({
    default: module.SettingsPanel,
  })),
);

const APP_NAME = "VoiceDeck";

function App() {
  const [page, setPage] = useState<PageId>("home");
  const [focusedHistoryId, setFocusedHistoryId] = useState<string | null>(null);
  const [isSettingsOpen, setIsSettingsOpen] = useState(false);
  const [hasOpenedSettings, setHasOpenedSettings] = useState(false);
  const [settingsNavigation, setSettingsNavigation] = useState<
    (SettingsTarget & { token: number }) | null
  >(null);

  if (isSettingsOpen && !hasOpenedSettings) {
    setHasOpenedSettings(true);
  }

  const openSettings = useCallback((target?: SettingsTarget) => {
    if (target) {
      setSettingsNavigation((previous) => ({
        ...target,
        token: (previous?.token ?? 0) + 1,
      }));
    }
    setIsSettingsOpen(true);
  }, []);

  useEffect(() => onSettingsToggle(() => setIsSettingsOpen((isOpen) => !isOpen)), []);
  useEffect(() => onOpenSettings(openSettings), [openSettings]);
  useEffect(
    () =>
      onNavigatePage((nextPage) => {
        setIsSettingsOpen(false);
        setPage(nextPage);
      }),
    [],
  );
  useEffect(
    () =>
      onEditAction((action) => {
        document.execCommand(action);
      }),
    [],
  );
  useEffect(
    () =>
      trackEditableFocus({ document, window }, (focused) => {
        setEditableFocused(focused).catch(console.error);
      }),
    [],
  );
  const openHistoryEntry = useCallback((historyId: string) => {
    setFocusedHistoryId(historyId);
    setPage("history");
  }, []);
  const clearFocusedHistory = useCallback(() => setFocusedHistoryId(null), []);
  const onboarding = useOnboarding();
  const theme = useSyncExternalStore(subscribeSettings, getThemePreference);
  const dictation = useDictation();
  const isOnboarding =
    dictation.state.available && onboarding.state.loaded && !onboarding.state.done;
  const isDeciding = !onboarding.state.loaded || !dictation.state.loaded;

  const pages = useMemo(
    () => (
      <AnimatePresence mode="wait" initial={false}>
        <motion.div
          key={page}
          className="h-full"
          initial={{ opacity: 0, x: 10 }}
          animate={{ opacity: 1, x: 0 }}
          exit={{ opacity: 0, x: -8 }}
          transition={{ duration: 0.2, ease: [0.22, 1, 0.36, 1] }}
        >
          <Suspense fallback={null}>
            {page === "home" && <Home />}
            {page === "history" && (
              <History focusedEntryId={focusedHistoryId} onFocusHandled={clearFocusedHistory} />
            )}
            {page === "dictionary" && <Dictionary onOpenHistory={openHistoryEntry} />}
          </Suspense>
        </motion.div>
      </AnimatePresence>
    ),
    [page, focusedHistoryId, clearFocusedHistory, openHistoryEntry],
  );

  if (isDeciding) return null;

  return (
    <MotionConfig reducedMotion="user">
      <TooltipProvider delay={300}>
        {/* On a Mac the page extends under the title bar, so it has to provide the strip the
            window is dragged by. */}
        {IS_MAC && <div data-tauri-drag-region className="fixed inset-x-0 top-0 z-60 h-7" />}
        {isOnboarding ? (
          <Suspense fallback={null}>
            <Onboarding />
          </Suspense>
        ) : (
          <div className="app-shell flex h-dvh min-h-[600px] min-w-[800px]">
            <Sidebar
              name={APP_NAME}
              page={page}
              onSelect={setPage}
              onOpenSettings={() => setIsSettingsOpen(true)}
            />
            <main className="app-canvas relative my-2.5 mr-2.5 min-w-0 flex-1 overflow-hidden rounded-[28px] bg-background">
              {pages}
            </main>
          </div>
        )}
        {hasOpenedSettings && (
          <Suspense fallback={null}>
            <SettingsPanel
              open={isSettingsOpen}
              onOpenChange={setIsSettingsOpen}
              navigationRequest={settingsNavigation}
            />
          </Suspense>
        )}
        {!isOnboarding && <MissingPermissions />}
        <Notices onOpenSettings={openSettings} />
        <Toaster
          position="bottom-center"
          theme={theme}
          visibleToasts={1}
          duration={2000}
          offset={{ bottom: 44 }}
        />
      </TooltipProvider>
    </MotionConfig>
  );
}

export default App;
