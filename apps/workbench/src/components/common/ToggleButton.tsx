import { Text } from "nsh";
import { Button } from "nsh/base";
import type { JSX } from "nsh/jsx-runtime";
import { styles } from "../../theme/styles";

export function ToggleButton(props: {
  testID: string;
  label: string | (() => string);
  selected: boolean | (() => boolean);
  disabled?: boolean | (() => boolean);
  tooltip?: JSX.Element;
  onPress: () => void;
}) {
  const readLabel = () => (typeof props.label === "function" ? props.label() : props.label);
  const readSelected = () => (typeof props.selected === "function" ? props.selected() : props.selected);
  const readDisabled = () => (typeof props.disabled === "function" ? props.disabled() : props.disabled);
  return (
    <Button
      testID={props.testID}
      onPress={props.onPress}
      disabled={readDisabled()}
      selected={readSelected()}
      tooltip={props.tooltip}
      style={[styles.button, readSelected() && styles.buttonSelected]}
      selectedStyle={styles.buttonSelected}
      disabledStyle={styles.disabledStyle}
    >
      <Text style={[styles.buttonText, readSelected() && styles.buttonTextSelected]}>
        {readLabel()}
      </Text>
    </Button>
  );
}
