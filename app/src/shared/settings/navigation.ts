import { useLocation, useNavigate } from "react-router";

interface FromState {
  from?: string;
}

/** Settings returns to the context it was opened from (APP_FLOW §1). */
export function useOpenSettings() {
  const navigate = useNavigate();
  const location = useLocation();
  return () => navigate("/settings", { state: { from: location.pathname } satisfies FromState });
}

export function useSettingsBack() {
  const navigate = useNavigate();
  const from = (useLocation().state as FromState | null)?.from;
  return () => navigate(from && from !== "/settings" ? from : "/");
}
