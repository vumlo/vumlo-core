-- ADR-0100. Final grades: course grading periods, period scopes, draft/published final grade
-- records, immutable history, declared published view, and university default period backfill.

CREATE SCHEMA final_grades;

CREATE TABLE final_grades.periods (
    id         uuid        PRIMARY KEY,
    course_id  uuid        NOT NULL REFERENCES teaching.courses (id) ON DELETE CASCADE,
    title      text        NOT NULL CHECK (title = btrim(title) AND char_length(title) BETWEEN 1 AND 100),
    position   integer     NOT NULL CHECK (position >= 0),
    source     text        NOT NULL CHECK (source IN ('whole_course', 'modules', 'periods')),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX periods_course_idx ON final_grades.periods (course_id, position, id);

CREATE TABLE final_grades.period_modules (
    period_id uuid NOT NULL REFERENCES final_grades.periods (id) ON DELETE CASCADE,
    module_id uuid NOT NULL REFERENCES content.modules (id) ON DELETE CASCADE,
    PRIMARY KEY (period_id, module_id)
);
CREATE INDEX period_modules_module_idx ON final_grades.period_modules (module_id);

CREATE TABLE final_grades.period_sources (
    period_id        uuid NOT NULL REFERENCES final_grades.periods (id) ON DELETE CASCADE,
    source_period_id uuid NOT NULL REFERENCES final_grades.periods (id) ON DELETE NO ACTION,
    PRIMARY KEY (period_id, source_period_id),
    CHECK (period_id <> source_period_id)
);

CREATE TABLE final_grades.grades (
    period_id         uuid         NOT NULL REFERENCES final_grades.periods (id) ON DELETE CASCADE,
    student_id        uuid         NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
    draft_score       numeric(6,2) CHECK (draft_score IS NULL OR draft_score >= 0),
    draft_status      text         CHECK (draft_status IN ('not_attested', 'exempt', 'passed', 'failed')),
    draft_comment     text         CHECK (draft_comment IS NULL OR (draft_comment = btrim(draft_comment) AND char_length(draft_comment) BETWEEN 1 AND 4000)),
    published_score   numeric(6,2) CHECK (published_score IS NULL OR published_score >= 0),
    published_status  text         CHECK (published_status IN ('not_attested', 'exempt', 'passed', 'failed')),
    published_comment text         CHECK (published_comment IS NULL OR (published_comment = btrim(published_comment) AND char_length(published_comment) BETWEEN 1 AND 4000)),
    published_at      timestamptz,
    updated_at        timestamptz  NOT NULL DEFAULT now(),
    PRIMARY KEY (period_id, student_id),
    CHECK (NOT (draft_score IS NOT NULL AND draft_status IS NOT NULL)),
    CHECK (NOT (published_score IS NOT NULL AND published_status IS NOT NULL))
);
CREATE INDEX grades_student_idx ON final_grades.grades (student_id);

CREATE TABLE final_grades.grade_history (
    id         uuid         PRIMARY KEY,
    period_id  uuid         NOT NULL REFERENCES final_grades.periods (id) ON DELETE CASCADE,
    student_id uuid         NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
    action     text         NOT NULL CHECK (action IN ('save_draft', 'apply_suggested', 'publish')),
    score      numeric(6,2) CHECK (score IS NULL OR score >= 0),
    status     text         CHECK (status IN ('not_attested', 'exempt', 'passed', 'failed')),
    comment    text,
    actor_id   uuid         REFERENCES auth.users (id) ON DELETE SET NULL,
    at         timestamptz  NOT NULL DEFAULT now(),
    CHECK (NOT (score IS NOT NULL AND status IS NOT NULL))
);
CREATE INDEX grade_history_lookup_idx ON final_grades.grade_history (period_id, student_id, at DESC, id DESC);

-- Declared view for layers above (learning / plugins): published values only, never draft_*.
CREATE VIEW final_grades.published_final_grades AS
SELECT period_id, student_id, published_score, published_status, published_comment, published_at
FROM final_grades.grades
WHERE published_at IS NOT NULL
   OR published_score IS NOT NULL
   OR published_status IS NOT NULL
   OR published_comment IS NOT NULL;

-- Backfill "Final" (whole_course, position = 0) for existing regular courses in university mode.
INSERT INTO final_grades.periods (id, course_id, title, position, source)
SELECT gen_random_uuid(), c.id, 'Final', 0, 'whole_course'
FROM teaching.courses c
WHERE c.kind = 'regular'
  AND EXISTS (SELECT 1 FROM org.installation WHERE mode = 'university')
  AND NOT EXISTS (
      SELECT 1 FROM final_grades.periods p WHERE p.course_id = c.id
  );
