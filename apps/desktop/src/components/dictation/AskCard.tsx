import { type MouseEvent, useEffect, useLayoutEffect, useRef } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import {
  AlertCircleIcon,
  Cancel01Icon,
  Copy01Icon,
  Settings01Icon,
  SparklesIcon,
  Tick02Icon,
} from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { useAskCard } from "@/hooks/useAskCard";
import { type AskCardDragTarget, shouldAutoScrollAskBody, shouldStartAskCardDrag } from "@/lib/ask";
import { describeProblem } from "@/lib/problem";

export function AskCard() {
  const { t } = useTranslation();
  const {
    view,
    copied,
    isPreview,
    width,
    minHeight,
    maxHeight,
    questionMaxHeight,
    autoScrollThresholdPx,
    dotDelayMs,
    dismiss,
    copy,
    openSettings,
    reportHeight,
    startDrag,
  } = useAskCard();

  const cardRef = useRef<HTMLDivElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const followScrollRef = useRef(true);

  const answerText = view.kind === "streaming" || view.kind === "done" ? view.answer : "";
  const copyTarget =
    view.kind === "streaming" || view.kind === "done"
      ? view.answer
      : view.kind === "error"
        ? view.question
        : "";
  const copyLabel = view.kind === "error" ? t("askCard.copyQuestion") : t("askCard.copyAnswer");

  useEffect(() => {
    if (view.kind === "thinking") {
      followScrollRef.current = true;
    }
  }, [view.kind]);

  useEffect(() => {
    const body = bodyRef.current;
    if (!body || !followScrollRef.current) return;
    if (view.kind === "streaming" || view.kind === "done") {
      body.scrollTop = body.scrollHeight;
    }
  }, [answerText, view.kind]);

  useLayoutEffect(() => {
    const card = cardRef.current;
    if (!card || view.kind === "hidden") return;
    const notify = () => {
      const measured = Math.ceil(card.getBoundingClientRect().height);
      reportHeight(measured);
    };
    notify();
    const observer = new ResizeObserver(notify);
    observer.observe(card);
    return () => observer.disconnect();
  }, [reportHeight, view.kind]);

  if (view.kind === "hidden") return null;

  const handleHeaderMouseDown = (event: MouseEvent<HTMLDivElement>) => {
    if (
      !shouldStartAskCardDrag({
        button: event.button,
        detail: event.detail,
        clientX: event.clientX,
        altKey: event.altKey,
        ctrlKey: event.ctrlKey,
        metaKey: event.metaKey,
        shiftKey: event.shiftKey,
        target: event.target as AskCardDragTarget,
        currentTarget: event.currentTarget as AskCardDragTarget,
      })
    ) {
      return;
    }
    event.preventDefault();
    startDrag();
  };

  return (
    <div
      className={
        isPreview
          ? "flex min-h-full items-center justify-center p-4"
          : "flex h-full w-full items-end justify-center"
      }
    >
      <div
        ref={cardRef}
        role="dialog"
        aria-label={t("home.modes.ask.name")}
        className="ask-card-shell flex flex-col overflow-hidden rounded-2xl"
        style={{
          width: isPreview ? `${width}px` : "100%",
          minHeight: `${minHeight}px`,
          maxHeight: `${maxHeight}px`,
        }}
      >
        <div
          onMouseDown={handleHeaderMouseDown}
          className="ask-card-header flex shrink-0 cursor-grab items-start gap-2.5 px-3.5 py-2.5 select-none active:cursor-grabbing"
        >
          <span
            aria-hidden
            className="ask-card-chip mt-0.5 flex size-6 shrink-0 items-center justify-center rounded-lg"
          >
            <HugeiconsIcon icon={SparklesIcon} strokeWidth={1.8} className="size-3.5" />
          </span>
          <p
            className="ask-card-scroll mt-0.5 min-w-0 flex-1 overflow-y-auto pr-1 text-[13px] leading-[18px] font-semibold break-words"
            style={{ maxHeight: `${questionMaxHeight}px` }}
          >
            {view.question}
          </p>
          <div data-no-drag className="flex shrink-0 cursor-default items-center gap-0.5">
            <button
              type="button"
              disabled={!copyTarget}
              data-copied={copied ? "true" : undefined}
              aria-label={copied ? t("askCard.copied") : copyLabel}
              title={copied ? t("askCard.copied") : copyLabel}
              onClick={() => void copy(copyTarget).catch(console.error)}
              className="ask-card-icon-btn inline-flex size-7 cursor-pointer items-center justify-center rounded-lg transition-colors disabled:pointer-events-none disabled:opacity-35"
            >
              <HugeiconsIcon
                icon={copied ? Tick02Icon : Copy01Icon}
                strokeWidth={1.8}
                className="size-3.5"
              />
            </button>
            <button
              type="button"
              aria-label={t("askCard.close")}
              title={t("askCard.close")}
              onClick={dismiss}
              className="ask-card-icon-btn inline-flex size-7 cursor-pointer items-center justify-center rounded-lg transition-colors"
            >
              <HugeiconsIcon icon={Cancel01Icon} strokeWidth={1.8} className="size-3.5" />
            </button>
          </div>
        </div>

        <div
          ref={bodyRef}
          onScroll={(event) => {
            const target = event.currentTarget;
            followScrollRef.current = shouldAutoScrollAskBody({
              scrollTop: target.scrollTop,
              clientHeight: target.clientHeight,
              scrollHeight: target.scrollHeight,
              thresholdPx: autoScrollThresholdPx,
            });
          }}
          className="ask-card-scroll min-h-0 flex-1 overflow-y-auto px-3.5 py-3"
        >
          {view.kind === "thinking" && (
            <div className="flex items-center gap-2 py-1 text-[13px] text-[var(--card-muted)]">
              <span className="flex items-center gap-1" aria-hidden>
                {[0, 1, 2].map((dot) => (
                  <span
                    key={dot}
                    className="size-1.5 animate-pulse rounded-full bg-[var(--card-accent)]"
                    style={{ animationDelay: `${dot * dotDelayMs}ms` }}
                  />
                ))}
              </span>
              <span>{t("askCard.thinking")}</span>
            </div>
          )}

          {(view.kind === "streaming" || view.kind === "done") && (
            <>
              <p className="text-[13.5px] leading-[21px] whitespace-pre-wrap break-words select-text">
                {view.answer}
                {view.kind === "streaming" && <span aria-hidden className="ask-caret" />}
              </p>
              {view.kind === "done" && view.truncated && (
                <p className="mt-2.5 text-[12px] leading-[17px] text-[var(--card-warn)]">
                  {t("askCard.truncated")}
                </p>
              )}
            </>
          )}

          {view.kind === "error" && (
            <div className="flex flex-col gap-2.5">
              <div className="ask-card-error-box flex items-start gap-2 rounded-xl px-3 py-2.5 text-[13px] leading-[18px]">
                <HugeiconsIcon
                  icon={AlertCircleIcon}
                  strokeWidth={1.8}
                  className="mt-0.5 size-4 shrink-0"
                />
                <div className="min-w-0 flex-1">
                  <p className="font-medium">{t("askCard.failed")}</p>
                  <p className="mt-0.5 opacity-90">{describeProblem(view.problem)}</p>
                </div>
              </div>
              <div className="flex items-center justify-end gap-2">
                {view.canOpenSettings && (
                  <button
                    type="button"
                    onClick={() => openSettings("models")}
                    className="ask-card-action-btn inline-flex h-7 items-center gap-1.5 rounded-lg px-2.5 text-[12px] font-medium transition-colors"
                  >
                    <HugeiconsIcon icon={Settings01Icon} strokeWidth={1.7} className="size-3.5" />
                    <span>{t("askCard.openSettings")}</span>
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => void copy(view.question).catch(console.error)}
                  className="ask-card-action-btn inline-flex h-7 items-center gap-1.5 rounded-lg px-2.5 text-[12px] font-medium transition-colors"
                >
                  <HugeiconsIcon
                    icon={copied ? Tick02Icon : Copy01Icon}
                    strokeWidth={1.7}
                    className="size-3.5"
                  />
                  <span>{copied ? t("askCard.copied") : t("askCard.copyQuestion")}</span>
                </button>
              </div>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
