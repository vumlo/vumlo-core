"use client";

import { Suspense } from "react";
import { AdminCoursesTabs } from "@/components/courses/AdminCoursesTabs";
import { StudentCourses } from "@/components/courses/StudentCourses";
import { TeacherCourses } from "@/components/courses/TeacherCourses";
import { isStudent, seesEveryCourse, useMe } from "@/lib/session";

function Courses() {
  const me = useMe();
  if (!me.data) return null;
  if (seesEveryCourse(me.data)) return <AdminCoursesTabs />;
  return isStudent(me.data) ? <StudentCourses /> : <TeacherCourses />;
}

export default function CoursesPage() {
  return (
    <Suspense fallback={null}>
      <Courses />
    </Suspense>
  );
}
