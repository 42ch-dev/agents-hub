import { Canvas, Path2D, Text, View, colorScheme } from "nsh";
import type { CanvasRenderingContext2D } from "nsh";
import { AgentsHub } from "agents-hub";
import type { HarnessCatalogEntryView, HarnessIconView } from "agents-hub";
import { styles } from "../../theme/styles";
import { color } from "../../theme/tokens";

export type HarnessIconColorMode = "monochrome" | "accent";
export type HarnessColorScheme = "light" | "dark";

const metaCache = new Map<string, HarnessCatalogEntryView | null>();
const iconCache = new Map<string, HarnessIconView>();
const pathCache = new Map<string, Path2D>();

export function harnessMetaFor(entry: string): HarnessCatalogEntryView | null {
  const cached = metaCache.get(entry);
  if (cached !== undefined) return cached;
  const meta = AgentsHub.harnessMeta(entry);
  metaCache.set(entry, meta);
  return meta;
}

export interface ResolvedHarnessPresentation {
  meta: HarnessCatalogEntryView | null;
  icon: HarnessIconView;
  label: string;
}

export function resolveHarnessPresentation(
  entry: string,
  displayName?: string | null,
): ResolvedHarnessPresentation {
  const meta = harnessMetaFor(entry);
  const fallbackLabel = displayName && displayName.length > 0 ? displayName : entry;
  const label = meta?.displayName ?? fallbackLabel;
  const lookupName = meta?.displayName ?? label;
  const iconKey = `${entry}\u0000${lookupName}`;
  let icon = iconCache.get(iconKey);
  if (icon === undefined) {
    icon = AgentsHub.harnessIconOrFallback(entry, lookupName);
    iconCache.set(iconKey, icon);
  }
  return { meta, icon, label };
}

export function harnessDisplayName(entry: string, fallback?: string | null): string {
  return harnessMetaFor(entry)?.displayName ?? (fallback && fallback.length > 0 ? fallback : entry);
}

export function harnessAccentColor(
  meta: HarnessCatalogEntryView | null,
  scheme: HarnessColorScheme,
): string | null {
  if (!meta) return null;
  return scheme === "dark" ? meta.accentColor.dark : meta.accentColor.light;
}

export function harnessIconPaint(
  meta: HarnessCatalogEntryView | null,
  mode: HarnessIconColorMode,
  scheme: HarnessColorScheme,
): string {
  if (mode === "accent") {
    const accent = harnessAccentColor(meta, scheme);
    if (accent) return accent;
  }
  return color("gray-1000");
}

export function viewBoxExtent(viewBox: string): { width: number; height: number } {
  const parts = viewBox.trim().split(/[\s,]+/).map((part) => Number(part));
  if (
    parts.length === 4 &&
    Number.isFinite(parts[2]) &&
    Number.isFinite(parts[3]) &&
    parts[2] > 0 &&
    parts[3] > 0
  ) {
    return { width: parts[2], height: parts[3] };
  }
  return { width: 24, height: 24 };
}

export type HarnessIconContext = Pick<
  CanvasRenderingContext2D,
  | "save"
  | "restore"
  | "scale"
  | "fillStyle"
  | "strokeStyle"
  | "lineWidth"
  | "lineJoin"
  | "lineCap"
  | "fill"
  | "stroke"
>;

export function drawHarnessIcon(
  ctx: HarnessIconContext,
  icon: HarnessIconView,
  size: number,
  paint: string,
): void {
  if (icon.kind !== "official" || icon.paths.length === 0) return;
  const extent = viewBoxExtent(icon.viewBox);
  const scale = Math.min(size / extent.width, size / extent.height);
  ctx.save();
  ctx.scale(scale, scale);
  ctx.fillStyle = paint;
  ctx.strokeStyle = paint;
  for (const pathEntry of icon.paths) {
    const pathKey = `${pathEntry.d}\u0000${pathEntry.fillRule ?? ""}\u0000${pathEntry.stroke ? "stroke" : "fill"}`;
    let path = pathCache.get(pathKey);
    if (path === undefined) {
      path = new Path2D(pathEntry.d);
      pathCache.set(pathKey, path);
    }
    if (pathEntry.stroke) {
      ctx.lineWidth = pathEntry.strokeWidth ?? 1.5;
      ctx.lineJoin = "round";
      ctx.lineCap = "round";
      ctx.stroke(path);
    } else {
      ctx.fill(path, pathEntry.fillRule);
    }
  }
  ctx.restore();
}

export function HarnessIcon(props: {
  entry: string;
  displayName?: string | null;
  size?: number;
  mode?: HarnessIconColorMode;
  testID?: string;
}) {
  const size = props.size ?? 18;
  const mode = props.mode ?? "monochrome";
  const { meta, icon } = resolveHarnessPresentation(props.entry, props.displayName);
  if (icon.kind === "official" && icon.paths.length > 0) {
    return (
      <View
        testID={props.testID}
        accessibilityElementsHidden
        importantForAccessibility="no-hide-descendants"
        style={{ width: size, height: size }}
      >
        <Canvas
          style={{ width: size, height: size }}
          draw={(ctx) => {
            const scheme: HarnessColorScheme = colorScheme() === "dark" ? "dark" : "light";
            drawHarnessIcon(ctx, icon, size, harnessIconPaint(meta, mode, scheme));
          }}
        />
      </View>
    );
  }
  return (
    <View
      testID={props.testID}
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      style={[
        styles.harnessIconChip,
        { width: size, height: size, borderRadius: Math.round(size * 0.25) },
      ]}
    >
      <Text
        testID={props.testID ? `${props.testID}-initials` : undefined}
        style={[
          styles.harnessIconText,
          {
            fontSize: Math.round(size * 0.42),
            color: harnessIconPaint(meta, mode, colorScheme() === "dark" ? "dark" : "light"),
          },
        ]}
      >
        {icon.initials ?? ""}
      </Text>
    </View>
  );
}
