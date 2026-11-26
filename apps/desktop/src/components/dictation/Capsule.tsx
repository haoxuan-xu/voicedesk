import { useTranslation } from "react-i18next";
import { useCapsule } from "@/hooks/useCapsule";
import { capsuleNoticeTranslation } from "@/lib/capsule";

export function Capsule() {
  const { t } = useTranslation();
  const { view, barMinHeightPx, dotDelayMs } = useCapsule();
  if (view.kind === "hidden") return null;

  const noticeText = (() => {
    if (view.kind !== "notice") return null;
    const translation = capsuleNoticeTranslation(view.notice);
    return "options" in translation ? t(translation.key, translation.options) : t(translation.key);
  })();

  return (
    <div className="flex h-full items-center justify-center px-1.5">
      <div className="flex min-h-9 max-h-10 min-w-24 max-w-full items-center justify-center gap-2 rounded-full bg-neutral-900/90 px-3 py-1 text-[11px] leading-[14px] font-medium text-white shadow-lg ring-1 ring-white/10 backdrop-blur">
        {view.kind === "listening" && (
          <div
            className="flex h-4 items-center gap-[3px]"
            aria-label={t("dictation.capsule.listening")}
          >
            {/* A bar is a dot when quiet and fills the row when loud. */}
            {view.levels.map((level, index) => (
              <span
                key={index}
                className="w-[3px] rounded-full bg-white transition-[height] duration-75"
                style={{
                  height: `calc(${barMinHeightPx}px + ${level} * (100% - ${barMinHeightPx}px))`,
                }}
              />
            ))}
          </div>
        )}
        {view.kind === "transcribing" && (
          <div
            className="flex items-center gap-2"
            aria-label={t(`dictation.capsule.${view.label ?? "transcribing"}`)}
          >
            <div className="flex items-center gap-1" aria-hidden="true">
              {[0, 1, 2].map((dot) => (
                <span
                  key={dot}
                  className="size-1.5 animate-pulse rounded-full bg-white"
                  style={{ animationDelay: `${dot * dotDelayMs}ms` }}
                />
              ))}
            </div>
            {view.label !== undefined && (
              <span className="whitespace-nowrap">{t(`dictation.capsule.${view.label}`)}</span>
            )}
          </div>
        )}
        {noticeText !== null && <span className="text-center text-balance">{noticeText}</span>}
      </div>
    </div>
  );
}
