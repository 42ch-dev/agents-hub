import { Text, View } from "nsh";
import type { JSX } from "nsh/jsx-runtime";
import { t } from "nsh/i18n";
import type { Profile, ProfileFilter } from "../../helpers/format";
import { styles } from "../../theme/styles";

export function profileLabel(profile: ProfileFilter): string {
  switch (profile) {
    case "all":
      return t("profile.all");
    case "agentic":
      return t("profile.agentic");
    case "structured_shot":
      return t("profile.structured_shot");
    case "pure_reasoning":
      return t("profile.pure_reasoning");
  }
}

export function ProfileGroup(props: { profile: Profile; children?: JSX.Element }) {
  return (
    <View testID={`profile-group-${props.profile}`} style={styles.profileGroup}>
      <Text testID={`profile-group-label-${props.profile}`} style={styles.label}>
        {profileLabel(props.profile)}
      </Text>
      {props.children}
    </View>
  );
}
