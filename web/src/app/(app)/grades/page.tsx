"use client";

import { useRouter } from "next/navigation";
import { useEffect } from "react";
import { StudentGrades } from "@/components/StudentGrades";
import { isStudent, useMe } from "@/lib/session";

export default function GradesPage() {
  const me = useMe();
  const router = useRouter();
  const known = !!me.data;
  const student = !!me.data && isStudent(me.data);
  useEffect(() => {
    if (known && !student) router.replace("/grading");
  }, [known, student, router]);
  return student ? <StudentGrades /> : null;
}
