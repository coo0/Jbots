import { mount, signal, Text, View } from "nsh";
import { bindShortcutById } from "../../src/shortcutsStore";
import { MarkdownDocumentEditor } from "../../src/ui/markdownEditor";
import { PromptReferenceEditor } from "../../src/ui/PromptReferenceEditor";

function EditorShortcuts() {
  const calls = signal("start");
  const record = (action: string) => { calls.update(previous => previous + " " + action); };
  const draft = signal("Hello");
  bindShortcutById("file.save", () => record("scene"));
  // Exercise an app binding that lets the editor handle the key first.
  bindShortcutById("search.global", () => record("search"), { overFocused: false });
  return (
    <View style={{ flex: 1 }}>
      <Text>{calls()}</Text>
      <PromptReferenceEditor
        inputLabel="composer" draft={draft} onChange={value => draft.set(value)}
        placeholder="" disabled={false} minHeight={48} maxHeight={96} fontSize={14} lineHeight={20}
      />
      <View style={{ flex: 1, minHeight: 0 }}>
        <MarkdownDocumentEditor
          documentName="notes.md" documentKey="notes.md" text="Notes" onChange={() => {}}
          accessibilityLabel="document" onSave={() => record("document")} onFind={() => record("find")}
        />
      </View>
    </View>
  );
}

mount(EditorShortcuts);
