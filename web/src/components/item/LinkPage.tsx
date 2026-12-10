"use client";

import { useMemo } from "react";
import { BlockRenderer } from "@/components/doc/BlockRenderer";
import { Icon } from "@/components/Icon";
import { useCourseInfo } from "@/lib/api/hooks/courses";
import { emptyDocument, linkBodyOf, type Item } from "@/lib/api/types";
import { dayLong } from "@/lib/format";
import { useT } from "@/lib/i18n";
import { DoneButton } from "./DoneButton";
import { ItemFrame, PreviewBanner } from "./ItemFrame";
import s from "./Item.module.css";

/** Defense-in-depth guard on external URLs rendered into `<a href>`. */
export function safeExternalUrl(raw: string | undefined): string | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!/^https?:\/\/[^\s/?#]/i.test(trimmed)) return null;
  try {
    const parsed = new URL(trimmed);
    return parsed.protocol === "http:" || parsed.protocol === "https:" ? trimmed : null;
  } catch {
    return null;
  }
}

function hostLabel(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

/** The page of a `link` item: optional description and an external link card with DoneButton. */
export function LinkPage({ item, courseId, staff }: { item: Item; courseId: string; staff: boolean }) {
  const t = useT();
  const info = useCourseInfo(courseId);
  const body = useMemo(() => linkBodyOf(item), [item]);
  const url = safeExternalUrl(body.url);
  const description = body.description ?? emptyDocument();
  return (
    <ItemFrame courseId={courseId} itemId={item.id}>
      {({ crumbs }) => (
        <div className={s.lecture}>
          <article className={s.article}>
            {staff && <PreviewBanner courseId={courseId} itemId={item.id} />}
            {crumbs}
            <div className={s.kind}>
              <span aria-hidden="true" className={s.kindIcon} data-kind="link"><Icon name="link" size={15} strokeWidth={2} /></span>
              <span className={s.kindLabel} data-kind="link">{t("row.link")}</span>
            </div>
            <h1 className={s.lectureTitle}>{item.title}</h1>
            <p className={s.byline}>{info.data?.owner_name}, {t("lecture.updated", { day: dayLong(item.updated_at) })}</p>
            {description.blocks.length > 0 && <BlockRenderer doc={description} />}
            {url ? (
              <div role="group" aria-label={t("link.card")} className={s.fileCard}>
                <span aria-hidden="true" className={s.linkIcon}><Icon name="link" size={22} strokeWidth={2} /></span>
                <span className={s.fileMain}>
                  <span className={s.fileName}>{hostLabel(url)}</span>
                  <span className={s.fileMeta}>{url}</span>
                </span>
                <a className="btn btn-primary" href={url} target="_blank" rel="noopener noreferrer">{t("link.open")}</a>
              </div>
            ) : (
              <p className="muted" style={{ marginTop: 24 }}>{t("link.noUrl")}</p>
            )}
            {!staff && <DoneButton item={item} courseId={courseId} />}
          </article>
        </div>
      )}
    </ItemFrame>
  );
}
