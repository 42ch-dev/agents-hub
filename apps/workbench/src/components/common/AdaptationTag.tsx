import { Text, View } from "nsh";
import {
  ADAPTATION_TONES,
  adaptationLabel,
  normalizeAdaptationStatus,
} from "../../helpers/capabilities";
import { styles } from "../../theme/styles";

export function AdaptationTag(props: { status: string | (() => string); testID?: string }) {
  const readStatus = () => (typeof props.status === "function" ? props.status() : props.status);
  const tone = () => ADAPTATION_TONES[normalizeAdaptationStatus(readStatus()) ?? "unadapted"];
  return (
    <View style={[styles.tag, tone() === "good" ? styles.tagGood : styles.tagBad]}>
      <Text
        testID={props.testID}
        style={[styles.tagText, tone() === "good" ? styles.tagTextGood : styles.tagTextBad]}
      >
        {adaptationLabel(readStatus())}
      </Text>
    </View>
  );
}
