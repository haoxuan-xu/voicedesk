import { useMemo } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import { Bar, BarChart, Cell, YAxis } from "recharts";
import { PauseIcon, PlayIcon } from "@hugeicons/core-free-icons";
import { Deferred } from "@/components/shared/Deferred";
import { Button } from "@/components/ui/button";
import { ChartContainer, type ChartConfig } from "@/components/ui/chart";
import { Slider } from "@/components/ui/slider";
import { useAudioPlayback } from "@/hooks/useAudioPlayback";
import { formatDuration } from "@/lib/format";
import { cn } from "@/lib/utils";

const WAVE = {} satisfies ChartConfig;

type PlayerLabels = { play: string; pause: string; position: string };

export function AudioPlayer({
  id,
  durationMs,
  labels,
  disabled = false,
  onError,
}: {
  id: string;
  durationMs: number;
  labels: PlayerLabels;
  disabled?: boolean;
  onError?: (error: unknown) => void;
}) {
  const {
    containerRef,
    isPlaying,
    isLoading,
    positionMs,
    durationMs: effectiveDurationMs,
    waveform,
    seekStepMs,
    seekLargeStepMs,
    toggle,
    seek,
  } = useAudioPlayback({ id, durationMs, disabled, onError });

  const bars = useMemo(
    () => waveform.map((height, index) => ({ index, span: [-height, height] })),
    [waveform],
  );

  const played =
    effectiveDurationMs > 0 ? Math.floor((positionMs / effectiveDurationMs) * waveform.length) : 0;

  const chart = useMemo(
    () => (
      <ChartContainer
        config={WAVE}
        className="audio-wave pointer-events-none absolute inset-0 aspect-auto size-full"
        aria-hidden
      >
        <BarChart
          data={bars}
          margin={{ top: 0, right: 0, bottom: 0, left: 0 }}
          barCategoryGap={1}
          accessibilityLayer={false}
        >
          <YAxis hide domain={[-1, 1]} />
          <Bar dataKey="span" radius={99} isAnimationActive={false}>
            {bars.map(({ index }) => (
              <Cell key={index} className={index < played ? "is-played" : undefined} />
            ))}
          </Bar>
        </BarChart>
      </ChartContainer>
    ),
    [bars, played],
  );

  const hasStarted = isPlaying || positionMs > 0;

  return (
    <div
      ref={containerRef}
      className={cn(
        "audio-player flex h-9 w-full min-w-0 max-w-[22rem] items-center gap-2.5 rounded-full py-1 pr-3.5 pl-1",
        isPlaying && "is-playing",
        disabled && "pointer-events-none opacity-50",
      )}
      inert={disabled}
      onClick={(event) => event.stopPropagation()}
    >
      <Button
        size="icon-sm"
        variant={isPlaying ? "default" : "secondary"}
        aria-label={isPlaying ? labels.pause : labels.play}
        className="size-7 rounded-full"
        disabled={isLoading}
        onClick={toggle}
      >
        <HugeiconsIcon
          icon={isPlaying ? PauseIcon : PlayIcon}
          strokeWidth={2}
          className={cn("size-3.5", !isPlaying && "translate-x-px")}
        />
      </Button>
      <div className="relative h-6 min-w-0 flex-1">
        {/* Drawn again only when playback passes another bar or real peaks arrive. */}
        <Deferred>{chart}</Deferred>
        {/* The slider is costly to build and only matters once the player is used. */}
        <Deferred>
          <Slider
            aria-label={labels.position}
            className="audio-slider absolute inset-0"
            min={0}
            max={Math.max(1, effectiveDurationMs)}
            step={seekStepMs}
            largeStep={seekLargeStepMs}
            value={[positionMs]}
            onValueChange={(value) => seek(Array.isArray(value) ? value[0] : value)}
          />
        </Deferred>
      </div>
      <span className="shrink-0 text-[11px] text-muted-foreground tabular-nums">
        {hasStarted ? `${formatDuration(positionMs)} / ` : ""}
        {formatDuration(effectiveDurationMs)}
      </span>
    </div>
  );
}
