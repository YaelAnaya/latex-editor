// Composition root: providers and the router. A memory router fits a single
// window with no URL bar; session restore (M2) decides the first route.
import { useState } from "react";
import { createMemoryRouter, RouterProvider } from "react-router";
import { CloseGuard } from "@/features/workspace/CloseGuard";
import { TooltipProvider } from "@/shared/ui/tooltip";
import { routes } from "./routes";
import { ThemeSync } from "./ThemeSync";

export function App({ initialPath = "/" }: { initialPath?: string }) {
  const [router] = useState(() => createMemoryRouter(routes, { initialEntries: [initialPath] }));
  return (
    <TooltipProvider delayDuration={400}>
      <ThemeSync />
      <CloseGuard />
      <RouterProvider router={router} />
    </TooltipProvider>
  );
}
