"use client";

import { useRouter } from "next/navigation";
import { useEffect } from "react";
import { GradingScreen } from "@/components/GradingScreen";
import { isStudent, useMe } from "@/lib/session";

export default function GradingPage() {
  const me = useMe();
  const router = useRouter();
  const student = !!me.data && isStudent(me.data);
  useEffect(() => {
    if (student) router.replace("/grades");
  }, [student, router]);
  return me.data && !student ? <GradingScreen /> : null;
}
