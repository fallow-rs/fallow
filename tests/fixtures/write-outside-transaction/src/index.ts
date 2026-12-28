import { PrismaClient } from "@prisma/client";

const prisma = new PrismaClient();

export async function payOrder(id: string) {
  await prisma.$transaction(async (tx) => {
    await tx.order.update({ where: { id }, data: { paid: true } });
    await prisma.payment.create({ data: { orderId: id } });
    // fallow-ignore-next-line write-outside-transaction
    await prisma.auditLog.create({ data: { orderId: id } });
  });
}
