-- ADR-0099, stage 2. Progress schema, per-course completion mode settings,
-- course completion live state + emit-once tracking, and silent backfill.

CREATE SCHEMA progress;

CREATE TABLE progress.course_settings (
    course_id       uuid        PRIMARY KEY REFERENCES teaching.courses (id) ON DELETE CASCADE,
    completion_mode text        NOT NULL DEFAULT 'all_tracked'
                                CHECK (completion_mode IN ('all_tracked', 'all_tracked_and_pass_mark', 'off')),
    updated_at      timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE progress.course_completions (
    course_id              uuid        NOT NULL REFERENCES teaching.courses (id) ON DELETE CASCADE,
    student_id             uuid        NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
    completed_at           timestamptz,
    completed_announced_at timestamptz,
    updated_at             timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (course_id, student_id)
);

CREATE INDEX course_completions_student_idx ON progress.course_completions (student_id);

-- Silent backfill for active students on regular published/archived courses that currently
-- satisfy `all_tracked` with at least one visible tracked item. Draft and template courses
-- are never evaluated or backfilled.
WITH visible_tracked_items AS (
    SELECT i.course_id, i.id AS item_id
    FROM content.items i
    JOIN content.modules m ON m.id = i.module_id
    LEFT JOIN content.modules p ON p.id = m.parent_id
    WHERE i.status = 'published'
      AND (i.publish_at IS NULL OR i.publish_at <= now())
      AND i.completion_policy <> 'none'
      AND m.status = 'published'
      AND (m.publish_at IS NULL OR m.publish_at <= now())
      AND (p.id IS NULL
           OR (p.status = 'published' AND (p.publish_at IS NULL OR p.publish_at <= now())))
),
course_tracked_counts AS (
    SELECT course_id, count(*) AS total_tracked
    FROM visible_tracked_items
    GROUP BY course_id
)
INSERT INTO progress.course_completions
    (course_id, student_id, completed_at, completed_announced_at)
SELECT em.course_id, em.user_id, now(), now()
FROM teaching.effective_members em
JOIN teaching.courses c ON c.id = em.course_id
JOIN course_tracked_counts ctc ON ctc.course_id = c.id
WHERE em.role = 'student'
  AND c.kind = 'regular'
  AND c.status IN ('published', 'archived')
  AND ctc.total_tracked > 0
  AND NOT EXISTS (
      SELECT 1
      FROM visible_tracked_items vti
      LEFT JOIN content.facts f
        ON f.item_id = vti.item_id AND f.student_id = em.user_id
      WHERE vti.course_id = em.course_id
        AND f.completed_at IS NULL
  );
