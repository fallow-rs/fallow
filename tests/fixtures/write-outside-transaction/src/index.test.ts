import { PrismaClient } from "@prisma/client";

const prisma = new PrismaClient();

await prisma.$transaction(async (tx) => {
  await tx.order.create({ data: { id: "a" } });
  await prisma.order.create({ data: { id: "b" } });
});
