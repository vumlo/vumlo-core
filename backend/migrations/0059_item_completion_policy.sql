-- ADR-0099, stage 1. Per-item completion policies, item completion timestamps, emit-once
-- tracking, and `content.fact_list`.

DROP VIEW content.assignment_list;
DROP VIEW content.item_list;

ALTER TABLE content.items
    ADD COLUMN completion_policy text NOT NULL DEFAULT 'marked',
    ADD COLUMN completion_min_score numeric(6,2);

UPDATE content.items
SET completion_policy = CASE
    WHEN kind = 'resource' THEN 'marked'
    WHEN id IN (SELECT item_id FROM content.assignments) AND type = 'no_submission' THEN 'graded'
    ELSE 'submitted'
END;

ALTER TABLE content.items
    ADD CONSTRAINT items_completion_policy_check
        CHECK (completion_policy IN ('none', 'marked', 'submitted', 'graded', 'score_at_least')),
    ADD CONSTRAINT items_completion_min_score_check
        CHECK (
            (completion_policy = 'score_at_least') = (completion_min_score IS NOT NULL)
            AND (completion_min_score IS NULL OR completion_min_score > 0)
        );

CREATE VIEW content.item_list AS
SELECT id, module_id, course_id, position, kind, type, title, status, publish_at, published_title,
       created_at, updated_at, last_published_at, announced_at,
       completion_policy, completion_min_score,
       (status = 'published'
        AND (title IS DISTINCT FROM published_title OR body IS DISTINCT FROM published_body))
           AS edited
FROM content.items;

CREATE VIEW content.assignment_list AS
SELECT a.item_id, i.type, a.config, a.max_points, a.is_bonus, a.due_at, a.on_deadline,
       a.accept_late, a.late_until, a.max_attempts, a.class_on, a.created_at, a.updated_at
FROM content.assignments a
JOIN content.items i ON i.id = a.item_id;

ALTER TABLE content.facts
    ADD COLUMN completed_at timestamptz,
    ADD COLUMN completed_announced_at timestamptz;

ALTER TABLE content.facts
    DROP CONSTRAINT facts_check,
    ADD CONSTRAINT facts_check CHECK (
        submitted_at IS NOT NULL
        OR published_score IS NOT NULL
        OR marked_at IS NOT NULL
        OR completed_at IS NOT NULL
        OR completed_announced_at IS NOT NULL
    );

UPDATE content.facts f
SET completed_at = COALESCE(f.marked_at, f.submitted_at, now())
FROM content.items i
WHERE i.id = f.item_id
  AND (
      (i.completion_policy = 'marked' AND f.marked_at IS NOT NULL)
      OR (i.completion_policy = 'submitted'
          AND (f.submitted_at IS NOT NULL OR f.published_score IS NOT NULL))
      OR (i.completion_policy = 'graded' AND f.published_score IS NOT NULL)
  );

-- Stamp `completed_announced_at` in a second pass because PostgreSQL UPDATE evaluates SET RHS
-- against the pre-update row.
UPDATE content.facts f
SET completed_announced_at = f.completed_at
FROM content.items i
JOIN content.modules m ON m.id = i.module_id
LEFT JOIN content.modules p ON p.id = m.parent_id
JOIN teaching.courses c ON c.id = i.course_id
WHERE i.id = f.item_id
  AND f.completed_at IS NOT NULL
  AND c.kind = 'regular'
  AND c.status IN ('published', 'archived')
  AND i.status = 'published'
  AND (i.publish_at IS NULL OR i.publish_at <= now())
  AND m.status = 'published'
  AND (m.publish_at IS NULL OR m.publish_at <= now())
  AND (p.id IS NULL
       OR (p.status = 'published' AND (p.publish_at IS NULL OR p.publish_at <= now())));

CREATE VIEW content.fact_list AS
SELECT item_id, student_id, submitted_at, published_score, marked_at, completed_at
FROM content.facts;
