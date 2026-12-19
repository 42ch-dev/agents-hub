import { token } from "nsh";

// Token names mirror DESIGN.md and DESIGN.dark.md; nsh.json supplies both palettes.
export type ThemeColor =
  | "background-100"
  | "background-200"
  | "background-300"
  | "gray-100"
  | "gray-200"
  | "gray-300"
  | "gray-400"
  | "gray-500"
  | "gray-600"
  | "gray-700"
  | "gray-800"
  | "gray-900"
  | "gray-1000"
  | "gray-alpha-400"
  | "blue-100"
  | "blue-400"
  | "blue-700"
  | "blue-800"
  | "blue-900"
  | "blue-1000"
  | "green-100"
  | "green-900"
  | "amber-100"
  | "amber-900"
  | "red-100"
  | "red-900";

export function color(name: ThemeColor): string {
  return token(name);
}
