// Composition root: wires features to shared services. Routing and the shell arrive in M1-02.
import { WelcomeView } from "../features/welcome/WelcomeView";

export function App() {
  return <WelcomeView />;
}
