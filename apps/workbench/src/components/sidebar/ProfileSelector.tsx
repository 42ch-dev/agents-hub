import { View } from "nsh";
import type { ProfileFilter } from "../../helpers/format";
import { styles } from "../../theme/styles";
import { ToggleButton } from "../common/ToggleButton";
import { profileLabel } from "./ProfileGroup";

const PROFILE_FILTERS: ProfileFilter[] = ["all", "agentic", "structured_shot", "pure_reasoning"];

export function ProfileSelector(props: {
  value: () => ProfileFilter;
  onChange: (next: ProfileFilter) => void;
}) {
  return (
    <View testID="profile-selector" style={styles.profileSelector}>
      <Each of={PROFILE_FILTERS} key={(filter) => filter}>
        {(filter) => (
          <ToggleButton
            testID={`profile-filter-${filter()}`}
            label={() => profileLabel(filter())}
            selected={() => props.value() === filter()}
            onPress={() => props.onChange(filter())}
          />
        )}
      </Each>
    </View>
  );
}
