"use client";

import { NotFoundScreen } from "@/components/StateScreen";
import { CourseProgress } from "@/components/course/CourseProgress";
import { useCourseAccess } from "@/components/course/useCourseAccess";
import { useT } from "@/lib/i18n";
import { useCourseId } from "@/lib/useRoute";

export default function CourseProgressPage() {
  const t = useT();
  const courseId = useCourseId();
  const { can, loading } = useCourseAccess(courseId);
  if (loading) return <p className="loading" role="status">{t("common.loading")}</p>;
  if (!can.view_grades) return <NotFoundScreen />;
  return <CourseProgress courseId={courseId} />;
}
