import { Text, View } from "nsh";
import { Tooltip } from "nsh/base";
import { styles } from "../../theme/styles";

export function CopyTooltip(props: {
  title: string | (() => string);
  lines: string[] | (() => string[]);
}) {
  const readTitle = () => (typeof props.title === "function" ? props.title() : props.title);
  const readLines = () => (typeof props.lines === "function" ? props.lines() : props.lines);
  return (
    <Tooltip placement="bottom" delay={150} style={styles.tooltip}>
      <View style={styles.tooltipContent}>
        <Text style={styles.tooltipTitle}>{readTitle()}</Text>
        <Each of={readLines()} key="index">
          {(line) => <Text style={styles.tooltipText}>{line()}</Text>}
        </Each>
      </View>
    </Tooltip>
  );
}
