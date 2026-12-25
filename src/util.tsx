import { Button, type ButtonProps } from "@mantine/core";
import { useEffect, useState, type ReactNode } from "react";
import type { Address, Provider, Snippet } from "./api";

export function escapeHtml(text: string): string {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

export function snippetHtml(snippet: Snippet | undefined): string {
  return snippet ? escapeHtml(snippet.text).replace(/\n/g, "<br>") : "";
}

export function who(a: Address): string {
  return a.name || a.address || "(unknown sender)";
}

export function initials(name: string): string {
  const parts = name.replace(/[^\p{L}\p{N}\s@.]/gu, "").split(/[\s@.]+/).filter(Boolean);
  return ((parts[0]?.[0] ?? "?") + (parts[1]?.[0] ?? "")).toUpperCase();
}

export function formatWhen(iso: string, long = false): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  if (long) {
    return d.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
  }
  const now = new Date();
  if (d.toDateString() === now.toDateString()) {
    return d.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
  }
  const sameYear = d.getFullYear() === now.getFullYear();
  return d.toLocaleDateString(undefined, { day: "numeric", month: "short", year: sameYear ? undefined : "numeric" });
}

export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

export function parseAddresses(text: string): { ok: string[]; bad: string[] } {
  const parts = text.split(/[,;\n]/).map((p) => p.trim()).filter(Boolean);
  const ok: string[] = [];
  const bad: string[] = [];
  for (const p of parts) {
    const inner = /<([^>]+)>/.exec(p)?.[1] ?? p;
    (/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(inner) ? ok : bad).push(inner);
  }
  return { ok, bad };
}

export function splitTerms(text: string): string[] {
  return text.split(",").map((t) => t.trim()).filter(Boolean);
}

export function newId(): string {
  return crypto.randomUUID();
}

export const providerNames: Record<Provider, string> = {
  office365: "Microsoft 365",
  outlook: "Outlook.com / Hotmail",
  gmail: "Gmail",
  imap: "IMAP",
  demo: "Sample mailbox",
};

/** A destructive button that asks for a second click instead of a dialog. */
export function ConfirmButton(props: ButtonProps & { onConfirm: () => void; children: ReactNode }) {
  const { onConfirm, children, ...rest } = props;
  const [armed, setArmed] = useState(false);
  useEffect(() => {
    if (!armed) return;
    const t = setTimeout(() => setArmed(false), 3000);
    return () => clearTimeout(t);
  }, [armed]);
  return (
    <Button
      variant={armed ? "filled" : "default"}
      {...rest}
      color={armed ? "red" : rest.color}
      onClick={(e) => {
        e.stopPropagation();
        if (armed) {
          setArmed(false);
          onConfirm();
        } else {
          setArmed(true);
        }
      }}
    >
      {armed ? "Click again to confirm" : children}
    </Button>
  );
}
