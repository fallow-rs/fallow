import type { PrismaClient } from "@prisma/client";

export async function subscribe(prisma: PrismaClient, userId: string, planId: string) {
  const existing = await prisma.subscription.findFirst({ where: { userId, planId } });
  if (existing) return existing;
  return prisma.subscription.create({ data: { userId, planId } });
}
