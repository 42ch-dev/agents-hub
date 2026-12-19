import { Text, View, colorScheme, setColorScheme } from "nsh";
import { t } from "nsh/i18n";
import { styles } from "../../theme/styles";
import { ToggleButton } from "./ToggleButton";

export function AppHeader(props: {
  language: () => "en" | "zh-CN";
  selectLanguage: (next: "en" | "zh-CN") => void;
}) {
  return (
    <View style={styles.headerRow}>
      <View>
        <Text style={styles.title}>{t("app.title")}</Text>
        <Text style={styles.subtitle}>{t("app.subtitle")}</Text>
      </View>
      <View style={styles.row}>
        <View style={styles.badge}>
          <Text style={styles.badgeText}>{t("app.badge")}</Text>
        </View>
        <ToggleButton
          testID="language-en"
          label={() => t("language.en")}
          selected={() => props.language() === "en"}
          onPress={() => props.selectLanguage("en")}
        />
        <ToggleButton
          testID="language-zh-CN"
          label={() => t("language.zh-CN")}
          selected={() => props.language() === "zh-CN"}
          onPress={() => props.selectLanguage("zh-CN")}
        />
        <ToggleButton
          testID="theme-light"
          label={() => t("theme.light")}
          selected={() => colorScheme() === "light"}
          onPress={() => setColorScheme("light")}
        />
        <ToggleButton
          testID="theme-dark"
          label={() => t("theme.dark")}
          selected={() => colorScheme() === "dark"}
          onPress={() => setColorScheme("dark")}
        />
      </View>
    </View>
  );
}
