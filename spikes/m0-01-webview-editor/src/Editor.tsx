import { useEffect, useRef } from "react";
import { EditorView } from "@codemirror/view";
import type { EditorState } from "@codemirror/state";
import { setTheme } from "./editor/setup";
import type { ThemeName } from "./editor/theme";

/**
 * Lifecycle adapter: React owns the container, CodeMirror owns the text.
 * The document is never mirrored into React state (TRD ADR-10).
 */
export function Editor(props: {
  state: EditorState;
  theme: ThemeName;
  onView: (view: EditorView | null) => void;
  onUpdate: (view: EditorView) => void;
}) {
  const host = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  const onUpdate = useRef(props.onUpdate);
  onUpdate.current = props.onUpdate;

  useEffect(() => {
    if (!host.current) return;
    const view = new EditorView({
      state: props.state,
      parent: host.current,
      dispatchTransactions: (trs, v) => {
        v.update(trs);
        if (trs.some((tr) => tr.docChanged || tr.selection)) onUpdate.current(v);
      },
    });
    viewRef.current = view;
    props.onView(view);
    onUpdate.current(view);
    view.focus();
    return () => { view.destroy(); viewRef.current = null; props.onView(null); };
    // A new EditorState means a new file: recreate the view.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.state]);

  useEffect(() => { if (viewRef.current) setTheme(viewRef.current, props.theme); }, [props.theme]);

  return <div ref={host} className="editor-host" />;
}
