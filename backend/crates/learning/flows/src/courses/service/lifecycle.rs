//! Creating, publishing, deleting and copying a course: each starts and ends in `teaching`,
//! and in between asks `content`, `assessment`, `gradebook`, `progress` and `final_grades` in the
//! order they are stacked (ADR-0093, ADR-0100).

use chrono::Utc;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::LearningError;
use access::Actor;
use events::{self, Event};
use teaching::{self, Course, CourseTitle};
use vumlo_config::InstitutionMode;

/// Creates a draft course owned by `actor`, and initializes a `"Final"` period when `mode` is
/// `InstitutionMode::University` (ADR-0100).
pub async fn create(
    conn: &mut PgConnection,
    actor: &Actor,
    mode: InstitutionMode,
    title: CourseTitle,
    term_id: Option<Uuid>,
    unit_id: Option<Uuid>,
) -> Result<Course, LearningError> {
    let course = teaching::create_course(conn, actor, title, term_id, unit_id).await?;
    final_grades::init_default_period(conn, mode, course.id).await?;
    Ok(course)
}

/// Moves a draft course to published. Publishing a published course changes nothing. Publishing
/// is what lets students see the assignments it was hiding, so those are announced to the
/// schedule in the same transaction (ADR-0091).
pub async fn publish(
    conn: &mut PgConnection,
    actor: &Actor,
    course_id: Uuid,
) -> Result<Course, LearningError> {
    let publication = teaching::publish_course(conn, actor, course_id).await?;
    if publication.changed {
        content::announce_visible(conn, Utc::now(), Some(course_id)).await?;
        events::emit(conn, Event::CourseProgressRecheck { course_id }).await?;
    }
    Ok(publication.course)
}

/// Deletes a course nobody has graded (assignment or final grade) or submitted work in. The
/// assignment and final-grade period rows are locked first and the guards ask in later statements,
/// so a grade write, final-grade write, or submit in flight is seen (ADR-0035 point 12, ADR-0048,
/// ADR-0100). The course row is locked before the assignment and period rows, as every writer of the
/// course does.
pub async fn delete(
    conn: &mut PgConnection,
    actor: &Actor,
    course_id: Uuid,
) -> Result<(), LearningError> {
    let access = teaching::begin_delete_course(conn, actor, course_id).await?;
    content::lock_course_assignments(conn, course_id).await?;
    final_grades::lock_course_periods(conn, course_id).await?;
    if gradebook::has_grades_in_course(conn, course_id).await? {
        return Err(LearningError::CourseHasGrades);
    }
    if final_grades::has_final_grades_in_course(conn, course_id).await? {
        return Err(LearningError::CourseHasFinalGrades);
    }
    if assessment::has_submitted_in_course(conn, course_id).await? {
        return Err(LearningError::CourseHasSubmissions);
    }
    final_grades::purge_course(conn, course_id).await?;
    progress::purge_course(conn, course_id).await?;
    gradebook::purge_course(conn, course_id).await?;
    assessment::purge_course(conn, course_id).await?;
    teaching::finish_delete_course(conn, actor, access, course_id).await?;
    Ok(())
}

/// A copy of the course for the next time: a template owned by the actor with the course's whole
/// tree as drafts.
pub async fn make_template(
    conn: &mut PgConnection,
    actor: &Actor,
    course_id: Uuid,
    title: Option<CourseTitle>,
) -> Result<Course, LearningError> {
    let template = teaching::new_template(conn, actor, course_id, title).await?;
    crate::files::lock_course_files(conn, course_id).await?;
    let ids = content::copy_course_content(conn, course_id, template.id).await?;
    gradebook::copy_layout(conn, course_id, template.id, &ids).await?;
    progress::copy_settings(conn, course_id, template.id).await?;
    final_grades::copy_periods(conn, course_id, template.id, &ids.modules).await?;
    Ok(template)
}

/// A draft course owned by the actor with the whole tree of a template they can edit, in `unit_id`
/// when given (the template's own unit is not taken over). Initializes `"Final"` in
/// `InstitutionMode::University` if the template had 0 periods (ADR-0100).
pub async fn create_from_template(
    conn: &mut PgConnection,
    actor: &Actor,
    mode: InstitutionMode,
    template_id: Uuid,
    title: Option<CourseTitle>,
    term_id: Option<Uuid>,
    unit_id: Option<Uuid>,
) -> Result<Course, LearningError> {
    let course =
        teaching::new_course_from_template(conn, actor, template_id, title, term_id, unit_id)
            .await?;
    crate::files::lock_course_files(conn, template_id).await?;
    let ids = content::copy_course_content(conn, template_id, course.id).await?;
    gradebook::copy_layout(conn, template_id, course.id, &ids).await?;
    progress::copy_settings(conn, template_id, course.id).await?;
    final_grades::copy_periods(conn, template_id, course.id, &ids.modules).await?;
    final_grades::init_default_period(conn, mode, course.id).await?;
    Ok(course)
}
