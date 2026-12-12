"use client";

import { useRouter } from "next/navigation";
import { useEffect } from "react";
import { AppIsland } from "@/components/app/AppIsland";
import { StudentHome } from "@/components/home/StudentHome";
import { TeacherHome } from "@/components/home/TeacherHome";
import { isStudent, seesEveryCourse, useMe } from "@/lib/session";

export default function Home() {
  const me = useMe();
  const router = useRouter();
  const everyCourse = !!me.data && seesEveryCourse(me.data);

  useEffect(() => {
    // The home of whoever sees every course (an administrator) is the list of them; administration is the console's (ADR-0095).
    if (everyCourse) router.replace("/courses");
  }, [everyCourse, router]);

  if (!me.data || everyCourse) return null;
  return (
    <>
      <AppIsland />
      {isStudent(me.data) ? <StudentHome user={me.data} /> : <TeacherHome user={me.data} />}
    </>
  );
}
