import { IconButton } from "@/components/ui/button";
import { Moon, Sun } from "lucide-react";
import { useIsDarkMode } from "@/hooks/useIsDarkMode";
import { applyTheme, setStoredTheme } from "@/lib/theme";

export function ThemeSwitch() {
  const isDark = useIsDarkMode();
  return (
    <IconButton
      size="icon-sm"
      aria-label={isDark ? "Switch to light mode" : "Switch to dark mode"}
      icon={isDark ? <Sun /> : <Moon />}
      onClick={() => {
        const next = isDark ? "light" : "dark";
        setStoredTheme(next);
        applyTheme(next);
      }}
    />
  );
}
