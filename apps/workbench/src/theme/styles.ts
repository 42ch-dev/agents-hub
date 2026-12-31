import type { InputStyle, TextStyle, ViewStyle } from "nsh";
import { color } from "./tokens";

const monoFont = "Menlo";

// Each style is a getter so token() is read during render and follows colorScheme.
export const styles = {
  get root(): ViewStyle {
    return { flex: 1, flexDirection: "row", backgroundColor: color("background-200") };
  },
  get sidebar(): ViewStyle {
    return {
      width: 360,
      backgroundColor: color("background-200"),
      borderRightWidth: 1,
      borderColor: color("gray-400"),
      padding: 14,
      gap: 10,
    };
  },
  get main(): ViewStyle {
    return { flex: 1, backgroundColor: color("background-100") };
  },
  get mainContent(): ViewStyle {
    return { padding: 14, gap: 10 };
  },
  get headerRow(): ViewStyle {
    return {
      flexDirection: "row",
      alignItems: "center",
      justifyContent: "space-between",
      gap: 10,
    };
  },
  get title(): TextStyle {
    return { fontSize: 18, fontWeight: "bold", color: color("gray-1000") };
  },
  get subtitle(): TextStyle {
    return { fontSize: 11, color: color("gray-900") };
  },
  get sectionTitle(): TextStyle {
    return { fontSize: 13, fontWeight: "bold", color: color("gray-1000") };
  },
  get label(): TextStyle {
    return { fontSize: 11, fontWeight: "bold", color: color("gray-900") };
  },
  get body(): TextStyle {
    return { fontSize: 12, color: color("gray-1000") };
  },
  get muted(): TextStyle {
    return { fontSize: 11, color: color("gray-900") };
  },
  get mono(): TextStyle {
    return { fontSize: 11, color: color("gray-1000"), fontFamily: monoFont };
  },
  get card(): ViewStyle {
    return {
      backgroundColor: color("background-100"),
      borderWidth: 1,
      borderColor: color("gray-400"),
      borderRadius: 10,
      padding: 12,
      gap: 8,
    };
  },
  get sidebarCard(): ViewStyle {
    return {
      backgroundColor: color("background-100"),
      borderWidth: 1,
      borderColor: color("gray-400"),
      borderRadius: 8,
      padding: 10,
      gap: 6,
    };
  },
  get bucketRows(): ViewStyle {
    return { marginTop: 6, gap: 6 };
  },
  get profileGroup(): ViewStyle {
    return { gap: 6 };
  },
  get attentionRow(): ViewStyle {
    return { gap: 4, paddingVertical: 4 };
  },
  get profileSelector(): ViewStyle {
    return { flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" };
  },
  get row(): ViewStyle {
    return { flexDirection: "row", alignItems: "center", gap: 8 };
  },
  get legendRow(): ViewStyle {
    return { flexDirection: "row", alignItems: "center", gap: 10 };
  },
  get legendItem(): ViewStyle {
    return { flexDirection: "row", alignItems: "center", gap: 3 };
  },
  get hintBadge(): ViewStyle {
    return {
      width: 13,
      height: 13,
      borderRadius: 7,
      backgroundColor: color("gray-100"),
      borderWidth: 1,
      borderColor: color("gray-500"),
      alignItems: "center",
      justifyContent: "center",
    };
  },
  get hintText(): TextStyle {
    return { fontSize: 9, fontWeight: "bold", color: color("gray-900") };
  },
  get tooltip(): ViewStyle {
    return {
      maxWidth: 360,
      backgroundColor: color("background-100"),
      borderWidth: 1,
      borderColor: color("gray-500"),
      borderRadius: 8,
      paddingHorizontal: 10,
      paddingVertical: 8,
    };
  },
  get tooltipContent(): ViewStyle {
    return { gap: 4, maxWidth: 340 };
  },
  get tooltipTitle(): TextStyle {
    return { fontSize: 11, fontWeight: "bold", color: color("gray-1000") };
  },
  get tooltipText(): TextStyle {
    return { fontSize: 11, color: color("gray-1000") };
  },
  get spacer(): ViewStyle {
    return { flex: 1 };
  },
  get button(): ViewStyle {
    return {
      backgroundColor: color("gray-100"),
      borderWidth: 1,
      borderColor: color("gray-500"),
      borderRadius: 6,
      paddingHorizontal: 10,
      paddingVertical: 6,
    };
  },
  get buttonSelected(): ViewStyle {
    return { backgroundColor: color("blue-100"), borderColor: color("blue-700") };
  },
  get buttonText(): TextStyle {
    return { fontSize: 12, color: color("gray-1000") };
  },
  get buttonTextSelected(): TextStyle {
    return { color: color("blue-700"), fontWeight: "bold" };
  },
  get primaryButton(): ViewStyle {
    return {
      backgroundColor: color("blue-700"),
      borderColor: color("blue-700"),
      borderRadius: 6,
      paddingHorizontal: 12,
      paddingVertical: 7,
    };
  },
  get primaryButtonText(): TextStyle {
    return { fontSize: 12, fontWeight: "bold", color: color("blue-1000") };
  },
  get dangerButton(): ViewStyle {
    return {
      backgroundColor: color("red-100"),
      borderColor: color("red-900"),
      borderRadius: 6,
      paddingHorizontal: 10,
      paddingVertical: 6,
    };
  },
  get dangerButtonText(): TextStyle {
    return { fontSize: 12, fontWeight: "bold", color: color("red-900") };
  },
  get disabledStyle(): ViewStyle {
    return { opacity: 0.4 };
  },
  get runtimeRow(): ViewStyle {
    return {
      flexDirection: "row",
      alignItems: "center",
      justifyContent: "space-between",
      gap: 8,
      backgroundColor: color("gray-100"),
      borderWidth: 1,
      borderColor: color("gray-400"),
      borderRadius: 6,
      paddingHorizontal: 8,
      paddingVertical: 6,
    };
  },
  get runtimeRowSelected(): ViewStyle {
    return { backgroundColor: color("blue-100"), borderColor: color("blue-700") };
  },
  get tagNeutral(): ViewStyle {
    return { backgroundColor: color("gray-100"), borderColor: color("gray-500") };
  },
  get badge(): ViewStyle {
    return {
      borderRadius: 999,
      paddingHorizontal: 7,
      paddingVertical: 2,
      backgroundColor: color("gray-100"),
      borderWidth: 1,
      borderColor: color("gray-500"),
    };
  },
  get badgeSelected(): ViewStyle {
    return { backgroundColor: color("blue-100"), borderColor: color("blue-700") };
  },
  get badgeText(): TextStyle {
    return { fontSize: 10, color: color("gray-900"), fontWeight: "bold" };
  },
  get badgeTextSelected(): TextStyle {
    return { fontSize: 10, color: color("blue-700"), fontWeight: "bold" };
  },
  get tag(): ViewStyle {
    return { borderRadius: 999, paddingHorizontal: 7, paddingVertical: 2, borderWidth: 1 };
  },
  get tagGood(): ViewStyle {
    return { backgroundColor: color("green-100"), borderColor: color("green-900") };
  },
  get tagWarn(): ViewStyle {
    return { backgroundColor: color("amber-100"), borderColor: color("amber-900") };
  },
  get tagBad(): ViewStyle {
    return { backgroundColor: color("red-100"), borderColor: color("red-900") };
  },
  get tagText(): TextStyle {
    return { fontSize: 10, fontWeight: "bold" };
  },
  get tagTextGood(): TextStyle {
    return { color: color("green-900") };
  },
  get tagTextWarn(): TextStyle {
    return { color: color("amber-900") };
  },
  get tagTextBad(): TextStyle {
    return { color: color("red-900") };
  },
  get tagTextNeutral(): TextStyle {
    return { color: color("gray-900") };
  },
  get taskRow(): ViewStyle {
    return {
      flexDirection: "row",
      alignItems: "center",
      justifyContent: "space-between",
      gap: 8,
      paddingVertical: 3,
    };
  },
  get taskCause(): TextStyle {
    return { fontSize: 11, color: color("red-900") };
  },
  get entryRow(): ViewStyle {
    return { gap: 2 };
  },
  get infoBox(): ViewStyle {
    return { backgroundColor: color("gray-100"), borderRadius: 6, padding: 8, gap: 4 };
  },
  get warningBox(): ViewStyle {
    return {
      backgroundColor: color("amber-100"),
      borderWidth: 1,
      borderColor: color("amber-900"),
      borderRadius: 6,
      padding: 8,
      gap: 4,
    };
  },
  get warningText(): TextStyle {
    return { fontSize: 11, color: color("amber-900") };
  },
  get refusalCard(): ViewStyle {
    return {
      backgroundColor: color("red-100"),
      borderWidth: 1,
      borderColor: color("red-900"),
      borderRadius: 8,
      padding: 10,
      gap: 4,
    };
  },
  get refusalTitle(): TextStyle {
    return { fontSize: 11, fontWeight: "bold", color: color("red-900") };
  },
  get refusalCode(): TextStyle {
    return { fontSize: 13, fontWeight: "bold", color: color("red-900"), fontFamily: monoFont };
  },
  get refusalMessage(): TextStyle {
    return { fontSize: 12, color: color("gray-1000") };
  },
  get input(): InputStyle {
    return {
      height: 30,
      paddingHorizontal: 8,
      paddingVertical: 4,
      borderRadius: 6,
      borderWidth: 1,
      borderColor: color("gray-500"),
      backgroundColor: color("background-100"),
      color: color("gray-1000"),
      placeholderColor: color("gray-900"),
      fontSize: 12,
    };
  },
  get readOnlyInput(): InputStyle {
    return { backgroundColor: color("gray-100") };
  },
  get promptInput(): InputStyle {
    return {
      height: 64,
      paddingHorizontal: 8,
      paddingVertical: 6,
      borderRadius: 6,
      borderWidth: 1,
      borderColor: color("gray-500"),
      backgroundColor: color("background-100"),
      color: color("gray-1000"),
      placeholderColor: color("gray-900"),
      fontSize: 12,
    };
  },
  get field(): ViewStyle {
    return { flex: 1, gap: 3 };
  },
  get runtimeEntry(): ViewStyle {
    return { flex: 1, flexDirection: "row", alignItems: "center", gap: 8 };
  },
  get harnessIconChip(): ViewStyle {
    return {
      alignItems: "center",
      justifyContent: "center",
      borderWidth: 1,
      borderColor: color("gray-500"),
      backgroundColor: color("gray-100"),
    };
  },
  get harnessIconText(): TextStyle {
    return { fontWeight: "bold" };
  },
  get harnessHeader(): ViewStyle {
    return { flexDirection: "row", alignItems: "center", gap: 8 };
  },
  get harnessHeaderName(): TextStyle {
    return { fontSize: 13, fontWeight: "bold", color: color("gray-1000") };
  },
  get harnessGuidance(): ViewStyle {
    return { gap: 2 };
  },
  get fieldRow(): ViewStyle {
    return { flexDirection: "row", gap: 8 };
  },
  get frameRow(): ViewStyle {
    return {
      flexDirection: "row",
      alignItems: "flex-start",
      gap: 8,
      paddingVertical: 4,
      borderBottomWidth: 1,
      borderBottomColor: color("gray-400"),
    };
  },
  get frameSeq(): TextStyle {
    return { fontSize: 11, color: color("gray-900"), fontFamily: monoFont, width: 34 };
  },
  get frameKind(): TextStyle {
    return {
      fontSize: 11,
      fontWeight: "bold",
      color: color("blue-700"),
      fontFamily: monoFont,
      width: 112,
    };
  },
  get frameDetail(): TextStyle {
    return { fontSize: 11, color: color("gray-1000"), fontFamily: monoFont, flex: 1 };
  },
  get feedBox(): ViewStyle {
    return {
      minHeight: 120,
      maxHeight: 260,
      backgroundColor: color("background-200"),
      borderWidth: 1,
      borderColor: color("gray-400"),
      borderRadius: 8,
      paddingHorizontal: 10,
      paddingVertical: 6,
    };
  },
  get proofRow(): ViewStyle {
    return { flexDirection: "row", justifyContent: "space-between", gap: 12, paddingVertical: 2 };
  },
  get proofKey(): TextStyle {
    return { fontSize: 11, color: color("gray-900"), fontFamily: monoFont };
  },
  get proofValue(): TextStyle {
    return { fontSize: 11, color: color("gray-1000"), fontFamily: monoFont };
  },
  get successBox(): ViewStyle {
    return {
      backgroundColor: color("green-100"),
      borderWidth: 1,
      borderColor: color("green-900"),
      borderRadius: 8,
      padding: 10,
      gap: 4,
    };
  },
  get successTitle(): TextStyle {
    return { fontSize: 12, fontWeight: "bold", color: color("green-900") };
  },
  get selectedBadge(): ViewStyle {
    return { backgroundColor: color("green-100"), borderColor: color("green-900") };
  },
  get selectedBadgeText(): TextStyle {
    return { color: color("green-900") };
  },
  get errorBadge(): ViewStyle {
    return { backgroundColor: color("red-100"), borderColor: color("red-900") };
  },
  get errorBadgeText(): TextStyle {
    return { color: color("red-900") };
  },
  get cardDisabled(): ViewStyle {
    return { opacity: 0.45 };
  },
  get disabledInput(): InputStyle {
    return {
      backgroundColor: color("gray-100"),
      color: color("gray-900"),
      placeholderColor: color("gray-900"),
    };
  },
  get catalogBody(): ViewStyle {
    return { gap: 12 };
  },
  get catalogDestination(): ViewStyle {
    return { gap: 4 };
  },
  get catalogPicker(): ViewStyle {
    return {
      flexDirection: "row",
      height: 300,
      minHeight: 300,
      borderWidth: 1,
      borderColor: color("gray-500"),
      borderRadius: 8,
      backgroundColor: color("background-100"),
      overflow: "hidden",
    };
  },
  get catalogRail(): ViewStyle {
    return {
      width: "30%",
      minWidth: 132,
      flexDirection: "column",
      overflow: "hidden",
      backgroundColor: color("background-200"),
      borderRightWidth: 1,
      borderColor: color("gray-400"),
    };
  },
  get catalogModelsColumn(): ViewStyle {
    return { flex: 1, minWidth: 0, flexDirection: "column", overflow: "hidden" };
  },
  get catalogColumnHeader(): ViewStyle {
    return {
      height: 32,
      minHeight: 32,
      flexShrink: 0,
      flexDirection: "row",
      alignItems: "center",
      justifyContent: "space-between",
      gap: 8,
      paddingHorizontal: 12,
      backgroundColor: color("background-200"),
      borderBottomWidth: 1,
      borderColor: color("gray-400"),
    };
  },
  get catalogColumnLabel(): TextStyle {
    return { fontSize: 12, fontWeight: 500, color: color("gray-900") };
  },
  get catalogColumnCount(): TextStyle {
    return { fontSize: 12, color: color("gray-900") };
  },
  get catalogListScroll(): ViewStyle {
    return { flex: 1, minHeight: 0 };
  },
  get catalogListRow(): ViewStyle {
    return {
      width: "100%",
      minHeight: 36,
      flexDirection: "row",
      alignItems: "center",
      justifyContent: "space-between",
      gap: 8,
      paddingHorizontal: 12,
      paddingVertical: 8,
      borderWidth: 0,
      borderRadius: 0,
      backgroundColor: "transparent",
    };
  },
  get catalogRowSelected(): ViewStyle {
    return { backgroundColor: color("blue-100") };
  },
  get catalogModelRowWrap(): ViewStyle {
    return { width: "100%" };
  },
  get catalogModelRow(): ViewStyle {
    return {
      borderBottomWidth: 1,
      borderBottomColor: color("gray-alpha-400"),
    };
  },
  get catalogModelRowSelected(): ViewStyle {
    return {
      backgroundColor: color("blue-100"),
      boxShadow: `inset 3px 0 0 ${color("blue-700")}`,
    };
  },
  get catalogRowText(): TextStyle {
    return { fontSize: 13, color: color("gray-1000") };
  },
  get catalogRowTextSelected(): TextStyle {
    return { color: color("blue-900"), fontWeight: 600 };
  },
  get catalogProviderCount(): TextStyle {
    return { fontSize: 12, color: color("gray-900") };
  },
  get catalogRowCountSelected(): TextStyle {
    return { color: color("blue-900") };
  },
  get catalogSelectedCheck(): TextStyle {
    return { fontSize: 12, fontWeight: "bold", color: color("blue-900") };
  },
  get catalogEmpty(): TextStyle {
    return { paddingHorizontal: 12, paddingVertical: 24, fontSize: 12, color: color("gray-900") };
  },
  get selectedMark(): TextStyle {
    return { fontSize: 12, fontWeight: "bold", color: color("green-900") };
  },
  get tableRow(): ViewStyle {
    return {
      flexDirection: "row",
      alignItems: "flex-start",
      gap: 8,
      paddingVertical: 4,
      borderBottomWidth: 1,
      borderBottomColor: color("gray-400"),
    };
  },
  get tableCellCapability(): ViewStyle {
    return { width: 170 };
  },
  get tableCellState(): ViewStyle {
    return { width: 180 };
  },
  get tableCellFlex(): ViewStyle {
    return { flex: 1 };
  },
};
