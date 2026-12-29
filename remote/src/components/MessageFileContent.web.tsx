import { useEffect, useState } from "react";
import type { MessageFile } from "../lib/messageFile";

type Props = { file: MessageFile; document: string | null; onError: (message: string) => void };

export const saveLabel = "Download file";
export const saveIcon = "download-outline" as const;

const fileUrl = (file: MessageFile) => URL.createObjectURL(new Blob([file.bytes], { type: file.mime }));

export async function saveMessageFile(file: MessageFile) {
  const link = window.document.createElement("a");
  link.href = fileUrl(file); link.download = file.name; link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 60_000);
}

export function MessageFileContent({ file, document }: Props) {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    if (document !== null) return;
    const value = fileUrl(file);
    setUrl(value);
    return () => URL.revokeObjectURL(value);
  }, [file, document]);
  const style = { flex: 1, width: "100%", minHeight: 0, border: 0, background: "#161616" };
  // Without same-origin access a page cannot reach the signed-in session.
  if (document !== null) return <iframe title={file.name} style={style} srcDoc={document}
    sandbox="allow-scripts allow-forms allow-popups allow-popups-to-escape-sandbox" />;
  if (navigator.pdfViewerEnabled === false) return <p style={{ margin: "auto", padding: 24, color: "#98989d", font: "14px system-ui", textAlign: "center" }}>
    This browser cannot show PDFs. Download the file to read it.
  </p>;
  return url ? <iframe title={file.name} style={style} src={url} /> : null;
}
