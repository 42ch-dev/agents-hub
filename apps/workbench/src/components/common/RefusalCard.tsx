import { Text, View } from "nsh";
import { t } from "nsh/i18n";
import { recoveryClassCopy, refusalCopy, trustFailureReasonCopy } from "../../helpers/format";
import type { WorkbenchRefusal } from "../../helpers/format";
import { styles } from "../../theme/styles";

export function RefusalCard(props: {
  title: string | (() => string);
  refusal: WorkbenchRefusal;
  testID: string;
}) {
  const readTitle = () => (typeof props.title === "function" ? props.title() : props.title);
  return (
    <View testID={props.testID} style={styles.refusalCard}>
      <Text style={styles.refusalTitle}>{readTitle()}</Text>
      <Text testID={`${props.testID}-code`} style={styles.refusalCode}>
        {props.refusal.code}
      </Text>
      <Text testID={`${props.testID}-human`} style={styles.refusalMessage}>
        {refusalCopy(props.refusal.code)}
      </Text>
      <Text style={styles.refusalMessage}>{props.refusal.message}</Text>
      <Text
        testID={`${props.testID}-prompt-dispatched`}
        style={styles.refusalMessage}
      >
        {t("refusal.promptDispatched", {
          value: props.refusal.promptDispatched ? "true" : "false",
        })}
      </Text>
      <If when={props.refusal.trustReason ?? null}>
        {(reason) => (
          <Text testID={`${props.testID}-trust-reason`} style={styles.refusalMessage}>
            {t("refusal.trustReasonLabel", { reason: trustFailureReasonCopy(reason()) })}
          </Text>
        )}
      </If>
      <If when={props.refusal.recoveryClass ?? null}>
        {(value) => (
          <Text testID={`${props.testID}-recovery`} style={styles.refusalMessage}>
            {t("refusal.recoveryClassLabel", { value: recoveryClassCopy(value()) })}
          </Text>
        )}
      </If>
    </View>
  );
}
