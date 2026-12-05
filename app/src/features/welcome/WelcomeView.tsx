// Features never import @tauri-apps/api directly; backend access goes through shared/ipc.
export function WelcomeView() {
  return (
    <main className="welcome">
      <h1>LaTeX Editor</h1>
      <p>Local-first LaTeX editing. Foundation build (M1).</p>
    </main>
  );
}
