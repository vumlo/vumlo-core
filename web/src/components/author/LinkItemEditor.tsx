"use client";

import Link from "next/link";
import { useMemo, useState } from "react";
import { BlockEditor } from "@/components/doc/BlockEditor";
import { Icon } from "@/components/Icon";
import { safeExternalUrl } from "@/components/item/LinkPage";
import { errorText } from "@/lib/api/client";
import { useEditorProfiles, useItemRevision, usePublishItem, usePublishRevision, useUpdateItem } from "@/lib/api/hooks/content";
import { emptyDocument, linkBodyOf, linkBodyToWire, type Document, type Feature, type Item } from "@/lib/api/types";
import { useAutosave } from "@/lib/autosave";
import { useT } from "@/lib/i18n";
import { itemHref } from "@/lib/routes";
import { AuthorBar } from "./AuthorBar";
import { CompletionPolicyField, completionPolicyPatch, useCompletionPolicy } from "./CompletionPolicyField";
import s from "./Author.module.css";

const FULL: Feature[] = ["headings", "text_styles", "links", "lists", "quote", "divider", "table", "code", "math", "mermaid", "video"];

/** The editor of a `link` item (ADR-0024): title, external URL (`http://`/`https://`), and optional description. */
export function LinkItemEditor({ item, courseId }: { item: Item; courseId: string }) {
  const t = useT();
  const profiles = useEditorProfiles();
  const revision = useItemRevision(item.id);
  const update = useUpdateItem(courseId);
  const publishItem = usePublishItem(courseId);
  const publishRevision = usePublishRevision(item.id, courseId);
  const [initial] = useState(() => linkBodyOf(item));
  const target = useMemo(() => ({ item: item.id }), [item.id]);
  const [initialDescription] = useState<Document>(() => initial.description ?? emptyDocument());
  const [description, setDescription] = useState(initialDescription);
  const [title, setTitle] = useState(item.title);
  const [url, setUrl] = useState(initial.url ?? "");
  const [completionPolicy, setCompletionPolicy] = useCompletionPolicy(item);
  const features = profiles.data?.profiles.find((p) => p.name === "full")?.features ?? FULL;

  const trimmedUrl = url.trim();
  const urlValid = trimmedUrl === "" || (trimmedUrl.length <= 2048 && safeExternalUrl(trimmedUrl) !== null);

  const draft = useMemo(() => ({ title, url, description, completionPolicy }), [title, url, description, completionPolicy]);
  const auto = useAutosave(draft, async (d) => {
    const clean = d.url.trim();
    if (clean !== "" && (clean.length > 2048 || safeExternalUrl(clean) === null)) {
      return undefined;
    }
    return update.run(item.id, {
      title: d.title.trim() || item.title,
      body: linkBodyToWire(d.url, d.description),
      ...completionPolicyPatch(d.completionPolicy, item.completion_policy),
    });
  });

  const rev = revision.data;
  const isDraft = item.status === "draft";
  const changed = !isDraft && !!rev?.has_unpublished_changes;
  const chip = isDraft ? { text: t("le.draftChip"), tone: "draft" as const } : changed ? { text: t("le.unpublishedChip"), tone: "accent" as const } : { text: t("cm.published"), tone: "ok" as const };
  const urlServerError = update.error?.errors.find((e) => e.field === "body.url")?.message;
  const error = errorText(publishItem.error ?? publishRevision.error ?? update.error);

  async function publish() {
    if (!urlValid || trimmedUrl === "") return;
    if (!(await auto.flush())) return;
    if (isDraft) await publishItem.run(item.id);
    else await publishRevision.run();
  }
  const canPublish = (isDraft || changed) && trimmedUrl !== "" && urlValid;

  return (
    <div className="container" style={{ paddingTop: 20 }}>
      <AuthorBar courseId={courseId} itemId={item.id} title={title} chip={chip} saved={auto.savedAt} pending={auto.pending} failed={auto.failed} error={error}>
        <Link href={itemHref(courseId, item.id)} className="btn">{t("cm.preview")}</Link>
        <button type="button" className="btn btn-primary" disabled={!canPublish || publishItem.pending || publishRevision.pending} onClick={publish}>{isDraft ? t("cm.publish") : t("le.publishChanges")}</button>
      </AuthorBar>
      <div className={s.canvas} style={{ maxWidth: 820 }}>
        <div className={s.sheet}>
          <div className="row" style={{ gap: 8, marginBottom: 12 }}>
            <span aria-hidden="true" style={{ display: "flex", alignItems: "center", justifyContent: "center", width: 26, height: 26, borderRadius: 7, background: "var(--link-tile)", color: "var(--link-fg)" }}><Icon name="link" size={15} strokeWidth={2} /></span>
            <span style={{ fontSize: 14, fontWeight: 600, color: "var(--link-fg)" }}>{t("row.link")}</span>
          </div>
          <label htmlFor="title" className="sr-only">{t("cm.title")}</label>
          <input id="title" className={s.titleInput} value={title} onChange={(e) => setTitle(e.target.value)} aria-invalid={!title.trim()} />
          {!title.trim() && <p className="hint" style={{ color: "var(--danger)", marginTop: 8 }}>{t("le.needsTitle")}</p>}

          <div className="field" style={{ marginTop: 24 }}>
            <label htmlFor="link-url">{t("link.url")}</label>
            <input
              id="link-url"
              className="input"
              type="url"
              placeholder="https://..."
              value={url}
              onChange={(e) => setUrl(e.target.value)}
              aria-invalid={!urlValid || !!urlServerError}
              aria-describedby="link-url-hint"
            />
            <p id="link-url-hint" className="hint" style={!urlValid || urlServerError ? { color: "var(--danger)" } : undefined}>
              {!urlValid ? t("link.urlError") : urlServerError ?? t("link.urlHint")}
            </p>
          </div>
          {trimmedUrl === "" && <p className="hint" style={{ marginTop: 8 }}>{t("link.needsUrl")}</p>}

          <h2 className="card-title" style={{ marginTop: 24 }}>{t("fe.description")}</h2>
          <p className="muted" style={{ margin: "0 0 8px", fontSize: 14 }}>{t("link.descriptionHint")}</p>
          <BlockEditor value={initialDescription} onChange={setDescription} features={features} label={t("fe.description")} mode="float" minHeight={160} uploadTarget={target} errors={update.error?.errors} errorPath="body.description" />
          <div style={{ marginTop: 24 }}>
            <CompletionPolicyField itemType={item.type} value={completionPolicy} onChange={setCompletionPolicy} error={update.error} />
          </div>
        </div>
      </div>
    </div>
  );
}
