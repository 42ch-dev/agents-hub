import { Text, View } from "nsh";
import { styles } from "../../theme/styles";
import { CopyTooltip } from "./CopyTooltip";

export function HintBadge(props: {
  testID: string;
  title: string | (() => string);
  lines: string[] | (() => string[]);
}) {
  return (
    <View
      testID={props.testID}
      style={styles.legendItem}
      tooltip={<CopyTooltip title={props.title} lines={props.lines} />}
    >
      <View style={styles.hintBadge}>
        <Text style={styles.hintText}>!</Text>
      </View>
    </View>
  );
}
