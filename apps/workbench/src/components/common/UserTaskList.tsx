import { Text, View } from "nsh";
import type { CapabilityView } from "agents-hub";
import {
  capabilityTasks,
  categoryLabel,
  categoryTextStyle,
  categoryToneStyle,
} from "../../helpers/capabilities";
import type { ReasonCategory, TaskSupport } from "../../helpers/capabilities";
import type { Profile } from "../../helpers/format";
import { styles } from "../../theme/styles";
import { CopyTooltip } from "./CopyTooltip";

export function UserTaskList(props: {
  capabilities: () => CapabilityView | null;
  support: () => TaskSupport | null;
  supportedProfiles: () => readonly Profile[] | null;
  overrideCategory?: () => ReasonCategory | null;
  testIDPrefix?: string;
}) {
  const prefix = () => props.testIDPrefix ?? "cap";
  const tasks = () =>
    capabilityTasks(
      props.capabilities(),
      props.support(),
      props.supportedProfiles(),
      props.overrideCategory?.() ?? null,
    );
  return (
    <View style={styles.entryRow}>
      <Each of={tasks()} key={(task) => task.key}>
        {(task) => (
          <View
            testID={`${prefix()}-${task().key}`}
            style={styles.taskRow}
            tooltip={<CopyTooltip title={() => task().technicalId} lines={() => [task().label]} />}
          >
            <Text style={styles.body}>{task().label}</Text>
            <View
              testID={`${prefix()}-reason-${task().key}`}
              style={[styles.tag, categoryToneStyle(task().category)]}
            >
              <Text style={[styles.tagText, categoryTextStyle(task().category)]}>
                {categoryLabel(task().category)}
              </Text>
            </View>
          </View>
        )}
      </Each>
    </View>
  );
}
