"use client";
import { saveAudit } from "./fs-action-mod";

export function AuditView() {
  return <button onClick={() => void saveAudit("open")}>Save</button>;
}
