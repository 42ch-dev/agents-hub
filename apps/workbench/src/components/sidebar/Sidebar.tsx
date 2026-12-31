import { Scroll, Text, View, signal } from "nsh";
import { Button, Collapsible, Tooltip } from "nsh/base";
import type { JSX } from "nsh/jsx-runtime";
import { t } from "nsh/i18n";
import {
  ADAPTATION_ORDER,
  ADAPTATION_REASONS,
  adaptationCopy,
  adaptationLabel,
  attentionReason,
  attentionRows,
  canonicalBucketRows,
  canonicalRuntimeRows,
  discoveryFailureReasonCopy,
  filterRowsByProfile,
  runtimeProfileGroups,
} from "../../helpers/capabilities";
import type {
  AdaptationStatus,
  AttentionRow,
  BucketRow,
  CanonicalRuntimeRow,
} from "../../helpers/capabilities";
import { entryProfiles, handlePrefix, isFixtureEntry } from "../../helpers/format";
import type { BucketName } from "../../helpers/format";
import type { WorkbenchStore } from "../../store/create-store";
import { styles } from "../../theme/styles";
import { AdaptationTag } from "../common/AdaptationTag";
import { HarnessIcon, harnessDisplayName } from "../common/HarnessIcon";
import { RefusalCard } from "../common/RefusalCard";
import { ProfileGroup } from "./ProfileGroup";
import { ProfileSelector } from "./ProfileSelector";

function AdaptationLegendTooltip(props: { status: AdaptationStatus }) {
  const reasons = ADAPTATION_REASONS[props.status];
  return (
    <Tooltip placement="bottom" delay={150} style={styles.tooltip}>
      <View style={styles.tooltipContent}>
        <Text style={styles.tooltipTitle}>{adaptationLabel(props.status)}</Text>
        <Each of={reasons} key="index">
          {(reason) => (
            <Text style={styles.tooltipText}>
              {reasons.length > 1
                ? `${reason()}: ${adaptationCopy(props.status, reason())}`
                : adaptationCopy(props.status, reason())}
            </Text>
          )}
        </Each>
      </View>
    </Tooltip>
  );
}

export function AdaptationLegend() {
  return (
    <View testID="adaptation-legend" style={styles.card}>
      <Text style={styles.sectionTitle}>{t("legend.title")}</Text>
      <View style={styles.legendRow}>
        <Each of={ADAPTATION_ORDER} key={(status, index) => `${status}-${String(index)}`}>
          {(status) => (
            <View
              testID={`legend-tooltip-${status()}`}
              style={styles.legendItem}
              tooltip={<AdaptationLegendTooltip status={status()} />}
            >
              <AdaptationTag status={status} testID={`legend-tag-${status()}`} />
              <View testID={`legend-hint-${status()}`} style={styles.hintBadge}>
                <Text style={styles.hintText}>!</Text>
              </View>
            </View>
          )}
        </Each>
      </View>
    </View>
  );
}

function AdaptationEntryRow(props: {
  bucket: BucketName;
  row: () => BucketRow;
  selected: boolean | (() => boolean);
  disabled: boolean | (() => boolean);
  onPress: () => void;
}) {
  const readSelected = () => (typeof props.selected === "function" ? props.selected() : props.selected);
  const readDisabled = () => (typeof props.disabled === "function" ? props.disabled() : props.disabled);
  return (
    <Button
      testID={`bucket-row-${props.bucket}-${props.row().spelling}`}
      onPress={props.onPress}
      disabled={readDisabled()}
      selected={readSelected()}
      style={[styles.runtimeRow, readSelected() && styles.runtimeRowSelected]}
      disabledStyle={styles.disabledStyle}
    >
      <View style={styles.runtimeEntry}>
        <HarnessIcon
          entry={props.row().entry}
          displayName={props.row().spelling}
          testID={`harness-icon-${props.bucket}-${props.row().entry}`}
        />
        <View style={styles.field}>
          <Text style={styles.body}>
            {harnessDisplayName(props.row().entry, props.row().spelling)}
          </Text>
          <If when={props.row().aliases.length > 0 ? props.row().aliases : null}>
            {(aliases) => (
              <Text
                testID={`bucket-aliases-${props.bucket}-${props.row().entry}`}
                style={styles.muted}
              >
                {t("discovery.aliases", { aliases: aliases().join(", ") })}
              </Text>
            )}
          </If>
        </View>
      </View>
      <If when={props.row().adaptation}>
        {(adaptation) => (
          <View
            testID={`adaptation-tooltip-${props.row().spelling}`}
            style={styles.legendItem}
            tooltip={
              <Tooltip placement="bottom" delay={150} style={styles.tooltip}>
                <View style={styles.tooltipContent}>
                  <Text style={styles.tooltipTitle}>{props.row().spelling}</Text>
                  <Text style={styles.tooltipText}>
                    {adaptationCopy(adaptation().status, adaptation().reason)}
                  </Text>
                </View>
              </Tooltip>
            }
          >
            <AdaptationTag
              status={() => adaptation().status}
              testID={`adaptation-${props.row().spelling}`}
            />
            <View testID={`adaptation-hint-${props.row().spelling}`} style={styles.hintBadge}>
              <Text style={styles.hintText}>!</Text>
            </View>
          </View>
        )}
      </If>
    </Button>
  );
}

function AttentionEntryRow(props: {
  row: () => AttentionRow;
  selected: boolean | (() => boolean);
  disabled: boolean | (() => boolean);
  retryDisabled: boolean | (() => boolean);
  onPress: () => void;
  onRetry: () => void;
}) {
  const readSelected = () => (typeof props.selected === "function" ? props.selected() : props.selected);
  const readDisabled = () => (typeof props.disabled === "function" ? props.disabled() : props.disabled);
  const readRetryDisabled = () =>
    typeof props.retryDisabled === "function" ? props.retryDisabled() : props.retryDisabled;
  const reason = () => attentionReason(props.row());
  return (
    <View style={styles.attentionRow}>
      <Button
        testID={`bucket-row-attention-${props.row().entry}`}
        onPress={props.onPress}
        disabled={readDisabled()}
        selected={readSelected()}
        style={[styles.runtimeRow, readSelected() && styles.runtimeRowSelected]}
        disabledStyle={styles.disabledStyle}
      >
        <View style={styles.runtimeEntry}>
          <HarnessIcon
            entry={props.row().entry}
            displayName={props.row().spelling}
            testID={`harness-icon-attention-${props.row().entry}`}
          />
          <View style={styles.field}>
            <Text style={styles.body}>
              {harnessDisplayName(props.row().entry, props.row().spelling)}
            </Text>
            <If when={props.row().aliases.length > 0 ? props.row().aliases : null}>
              {(aliases) => (
                <Text
                  testID={`bucket-aliases-attention-${props.row().entry}`}
                  style={styles.muted}
                >
                  {t("discovery.aliases", { aliases: aliases().join(", ") })}
                </Text>
              )}
            </If>
          </View>
        </View>
        <AdaptationTag
          status={() => props.row().adaptation?.status ?? ""}
          testID={`adaptation-${props.row().spelling}`}
        />
      </Button>
      <Text testID={`attention-cause-${props.row().entry}`} style={styles.body}>
        {reason() === "untrusted_file"
          ? t("discovery.needsAttention.cause.untrusted_file")
          : t("discovery.needsAttention.cause.discovery_probe_failed")}
      </Text>
      <If when={props.row().failureReason}>
        {(failureReason) => (
          <Text testID={`attention-reason-${props.row().entry}`} style={styles.muted}>
            {discoveryFailureReasonCopy(failureReason())}
          </Text>
        )}
      </If>
      <Text testID={`attention-remediation-${props.row().entry}`} style={styles.muted}>
        {reason() === "untrusted_file"
          ? t("discovery.needsAttention.remediation.untrusted_file")
          : t("discovery.needsAttention.remediation.discovery_probe_failed")}
      </Text>
      <If when={reason() === "discovery_probe_failed"}>
        {() => (
          <Button
            testID={`attention-retry-${props.row().entry}`}
            onPress={props.onRetry}
            disabled={readRetryDisabled()}
            style={styles.button}
            disabledStyle={styles.disabledStyle}
          >
            <Text style={styles.buttonText}>{t("discovery.needsAttention.retry")}</Text>
          </Button>
        )}
      </If>
    </View>
  );
}

function Bucket(props: {
  name: "runtimes" | "attention";
  count: number | (() => number);
  children?: JSX.Element;
}) {
  const readCount = () => (typeof props.count === "function" ? props.count() : props.count);
  return (
    <View testID={`bucket-${props.name}`} style={styles.sidebarCard}>
      <View style={styles.row}>
        <Text style={styles.label}>
          {props.name === "runtimes"
            ? t("discovery.buckets.runtimes")
            : t("discovery.buckets.needsAttention")}
        </Text>
        <View style={styles.spacer} />
        <Text style={styles.muted}>{String(readCount())}</Text>
      </View>
      {props.children}
    </View>
  );
}

function EmptyBucket() {
  return <Text style={styles.muted}>{t("discovery.empty")}</Text>;
}

export function Sidebar(props: { store: WorkbenchStore }) {
  const store = props.store;
  const notInstalledOpen = signal(false);
  const selected = () => store.selected();
  const currentFilter = () => store.profileFilter();
  const filteredRuntimes = () =>
    filterRowsByProfile(canonicalRuntimeRows(store.discovery()), currentFilter());
  const filteredNotInstalled = () =>
    filterRowsByProfile(canonicalBucketRows(store.discovery(), "notInstalled"), currentFilter());
  const filteredAttention = () =>
    filterRowsByProfile(attentionRows(store.discovery()), currentFilter());

  function loopbackEligible(entry: string): boolean {
    return (
      entry === "fixture-scripted" ||
      entryProfiles(store.discovery(), entry).includes("pure_reasoning")
    );
  }

  function bucketRowSelected(spelling: string): boolean {
    const current = selected();
    return (
      current !== null &&
      current.handle === null &&
      (current.spelling === spelling || current.entry === spelling)
    );
  }

  function discoverySummaryText(): string {
    if (store.discovering()) return t("discovery.discovering");
    const current = store.discovery();
    if (!current) return t("discovery.waiting");
    return t("discovery.status", {
      verified: filteredRuntimes().length,
      notInstalled: filteredNotInstalled().length,
      attention: filteredAttention().length,
    });
  }

  return (
    <View testID="discovery-panel" style={styles.sidebar}>
      <ProfileSelector
        value={currentFilter}
        onChange={(next) => store.setProfileFilter(next)}
      />
      <View style={styles.headerRow}>
        <View>
          <Text style={styles.title}>{t("discovery.title")}</Text>
          <Text style={styles.subtitle}>{t("discovery.subtitle")}</Text>
        </View>
        <Button
          testID="refresh-discovery"
          onPress={() => void store.discover()}
          disabled={store.discovering() || store.sessionOpen() || store.opening() || store.closing()}
          style={styles.button}
          disabledStyle={styles.disabledStyle}
        >
          <Text style={styles.buttonText}>
            {store.discovering() ? t("app.refreshing") : t("app.refresh")}
          </Text>
        </Button>
      </View>
      <Text testID="discovery-status" style={styles.muted}>
        {discoverySummaryText()}
      </Text>
      <If when={store.discoveryError()}>
        {(error) => (
          <RefusalCard
            title={() => t("discovery.errorTitle")}
            refusal={error()}
            testID="discovery-error"
          />
        )}
      </If>
      <Scroll testID="discovery-scroll" style={styles.spacer} contentStyle={{ gap: 8 }}>
        <Bucket name="runtimes" count={() => filteredRuntimes().length}>
          <Each
            of={runtimeProfileGroups(store.discovery(), currentFilter())}
            key={(group) => group.profile}
          >
            {(group) => (
              <ProfileGroup profile={group().profile}>
                <Each
                  of={group().rows}
                  key={(runtime, index) => `${runtime.entry}-${String(index)}`}
                >
                  {(runtime) => (
                    <Button
                      testID={`runtime-${runtime().entry}`}
                      onPress={() =>
                        store.selectRuntime(
                          { handle: runtime().handle, entry: runtime().entry },
                          store.mode(),
                        )
                      }
                      disabled={
                        store.sessionOpen() ||
                        store.opening() ||
                        store.closing() ||
                        (store.mode() === "real" && isFixtureEntry(runtime().entry)) ||
                        (store.mode() === "loopback" && !loopbackEligible(runtime().entry)) ||
                        runtime().entry === "fixture-latency-process"
                      }
                      style={[
                        styles.runtimeRow,
                        selected()?.handle === runtime().handle && styles.runtimeRowSelected,
                      ]}
                      disabledStyle={styles.disabledStyle}
                    >
                      <View style={styles.runtimeEntry}>
                        <HarnessIcon
                          entry={runtime().entry}
                          testID={`harness-icon-runtime-${runtime().entry}`}
                        />
                        <View style={styles.field}>
                          <Text style={styles.body}>{harnessDisplayName(runtime().entry)}</Text>
                          <Text style={styles.mono}>{handlePrefix(runtime().handle)}</Text>
                          <If when={runtime().aliases.length > 0 ? runtime().aliases : null}>
                            {(aliases) => (
                              <Text
                                testID={`runtime-aliases-${runtime().entry}`}
                                style={styles.muted}
                              >
                                {t("discovery.aliases", { aliases: aliases().join(", ") })}
                              </Text>
                            )}
                          </If>
                        </View>
                      </View>
                      <AdaptationTag
                        status={() => runtime().adaptation?.status ?? ""}
                        testID={`adaptation-${runtime().entry}`}
                      />
                      <View style={styles.badge}>
                        <Text style={styles.badgeText}>
                          {isFixtureEntry(runtime().entry)
                            ? t("discovery.fixture")
                            : t("discovery.real")}
                        </Text>
                      </View>
                    </Button>
                  )}
                </Each>
              </ProfileGroup>
            )}
          </Each>
          <If when={filteredRuntimes().length === 0}>
            {() => <EmptyBucket />}
          </If>
        </Bucket>

        <View testID="bucket-notInstalled" style={styles.sidebarCard}>
          <Collapsible
            open={notInstalledOpen()}
            content={
              <View style={styles.bucketRows}>
                <Each
                  of={filteredNotInstalled()}
                  key={(row, index) => `${row.entry}-${String(index)}`}
                >
                  {(row) => (
                    <AdaptationEntryRow
                      bucket="notInstalled"
                      row={row}
                      selected={() => bucketRowSelected(row().spelling)}
                      disabled={() => store.sessionOpen() || store.opening() || store.closing()}
                      onPress={() => store.selectInspection(row().spelling)}
                    />
                  )}
                </Each>
                <If when={filteredNotInstalled().length === 0}>
                  {() => <EmptyBucket />}
                </If>
              </View>
            }
          >
            <Button
              testID="bucket-notInstalled-toggle"
              onPress={() => notInstalledOpen.set(!notInstalledOpen())}
              accessibilityState={{ expanded: notInstalledOpen() }}
              expanded={notInstalledOpen()}
              style={styles.row}
            >
              <View style={[styles.row, styles.spacer]}>
                <Text style={styles.label}>{t("discovery.buckets.notInstalled")}</Text>
                <View style={styles.spacer} />
                <Text style={styles.muted}>{String(filteredNotInstalled().length)}</Text>
              </View>
            </Button>
          </Collapsible>
        </View>

        <If when={filteredAttention().length > 0}>
          {() => (
            <Bucket name="attention" count={() => filteredAttention().length}>
              <Each
                of={filteredAttention()}
                key={(row, index) => `${row.entry}-${String(index)}`}
              >
                {(row) => (
                  <AttentionEntryRow
                    row={row}
                    selected={() => bucketRowSelected(row().spelling)}
                    disabled={() => store.sessionOpen() || store.opening() || store.closing()}
                    retryDisabled={() =>
                      store.discovering() ||
                      store.sessionOpen() ||
                      store.opening() ||
                      store.closing()
                    }
                    onPress={() => store.selectInspection(row().spelling)}
                    onRetry={() => void store.discover()}
                  />
                )}
              </Each>
            </Bucket>
          )}
        </If>
      </Scroll>
    </View>
  );
}
