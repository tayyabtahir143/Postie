// Looking at an attachment inside the app, without saving it first.
import { Button, Group, Loader, Modal, Text } from "@mantine/core";
import { Download, ExternalLink } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { api, type AttachmentInfo } from "./api";

type Kind = "image" | "pdf" | "text" | "none";

const TEXT_TYPES = /^(text\/|application\/(json|xml|x-yaml|x-sh|javascript))/i;
const TEXT_NAMES = /\.(txt|md|log|csv|json|xml|ya?ml|ini|conf|ics|html?|css|js|ts|py|rs|go|sh|sql|toml)$/i;

/** What kind of preview a file gets. Pictures that can carry scripts (SVG) are shown as text. */
export function previewKind(a: AttachmentInfo): Kind {
  const type = a.contentType.toLowerCase();
  if (/^image\/(png|jpe?g|gif|webp|bmp|avif)$/.test(type) || /\.(png|jpe?g|gif|webp|bmp|avif)$/i.test(a.name)) return "image";
  if (type === "application/pdf" || /\.pdf$/i.test(a.name)) return "pdf";
  if (TEXT_TYPES.test(type) || TEXT_NAMES.test(a.name) || /\.svg$/i.test(a.name)) return "text";
  return "none";
}

const PAGES_AT_MOST = 40;
const TEXT_AT_MOST = 400_000;

function bytesOf(base64: string): Uint8Array {
  const raw = atob(base64);
  const out = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i);
  return out;
}

function mimeOf(a: AttachmentInfo): string {
  const ext = a.name.split(".").pop()?.toLowerCase() ?? "";
  const byName: Record<string, string> = { png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp", bmp: "image/bmp", avif: "image/avif" };
  return byName[ext] ?? a.contentType;
}

export function Preview(props: { account: string; messageId: string; attachment: AttachmentInfo; onClose: () => void; onSave: () => void; onOpen: () => void; notify: (message: string, bad?: boolean) => void }) {
  const { account, messageId, attachment } = props;
  const kind = previewKind(attachment);
  const [state, setState] = useState<{ image?: string; text?: string; pages?: number; clipped?: boolean; error?: string } | null>(null);
  const pagesBox = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let cancelled = false;
    let url = "";
    (async () => {
      try {
        const file = await api.previewAttachment(account, messageId, attachment.id);
        if (cancelled) return;
        const bytes = bytesOf(file.data);
        if (kind === "image") {
          url = URL.createObjectURL(new Blob([bytes.buffer as ArrayBuffer], { type: mimeOf(attachment) }));
          setState({ image: url });
        } else if (kind === "text") {
          const text = new TextDecoder("utf-8", { fatal: false }).decode(bytes);
          setState({ text: text.slice(0, TEXT_AT_MOST), clipped: text.length > TEXT_AT_MOST });
        } else if (kind === "pdf") {
          const pdfjs = await import("pdfjs-dist/legacy/build/pdf.mjs");
          const worker = await import("pdfjs-dist/legacy/build/pdf.worker.mjs?url");
          pdfjs.GlobalWorkerOptions.workerSrc = worker.default;
          // No scripts from the file are run, and nothing is fetched from the internet.
          const doc = await pdfjs.getDocument({ data: bytes, enableXfa: false, disableAutoFetch: true, disableStream: true }).promise;
          if (cancelled) return;
          const count = Math.min(doc.numPages, PAGES_AT_MOST);
          setState({ pages: doc.numPages, clipped: doc.numPages > PAGES_AT_MOST });
          for (let n = 1; n <= count; n++) {
            const page = await doc.getPage(n);
            if (cancelled || !pagesBox.current) return;
            const viewport = page.getViewport({ scale: 1.5 });
            const canvas = document.createElement("canvas");
            canvas.width = viewport.width;
            canvas.height = viewport.height;
            canvas.className = "pdf-page";
            pagesBox.current.appendChild(canvas);
            await page.render({ canvas, canvasContext: canvas.getContext("2d")!, viewport }).promise;
          }
        }
      } catch (e) {
        if (!cancelled) setState({ error: String(e) });
      }
    })();
    return () => {
      cancelled = true;
      if (url) URL.revokeObjectURL(url);
    };
  }, [account, messageId, attachment, kind]);

  return (
    <Modal opened onClose={props.onClose} title={attachment.name} size="80%" centered classNames={{ body: "preview-body" }}>
      <Group gap="xs" className="preview-bar">
        <Button size="xs" variant="default" leftSection={<Download size={14} />} onClick={props.onSave}>
          Save to Downloads
        </Button>
        <Button size="xs" variant="default" leftSection={<ExternalLink size={14} />} onClick={props.onOpen}>
          Open in its usual app
        </Button>
        {state?.pages !== undefined && (
          <Text size="xs" c="dimmed">
            {state.pages} page{state.pages === 1 ? "" : "s"}
            {state.clipped && `, showing the first ${PAGES_AT_MOST}`}
          </Text>
        )}
      </Group>
      <div className="preview-area">
        {state === null && <Loader size="sm" />}
        {state?.error && (
          <Text c="red" size="sm">
            This file couldn't be shown here: {state.error}
          </Text>
        )}
        {state?.image && <img src={state.image} alt={attachment.name} />}
        {state?.text !== undefined && (
          <pre>
            {state.text}
            {state.clipped && "\n\n… the rest is not shown. Save the file to see all of it."}
          </pre>
        )}
        {kind === "pdf" && <div ref={pagesBox} className="pdf-pages" />}
      </div>
    </Modal>
  );
}
