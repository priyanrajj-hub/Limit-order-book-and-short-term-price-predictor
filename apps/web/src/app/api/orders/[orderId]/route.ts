import { NextResponse } from 'next/server';
import { metric } from '@vercel/functions';
import { getSql, hasDatabaseUrl } from '@/lib/db';

export const dynamic = 'force-dynamic';

export async function PATCH(
  _req: Request,
  context: { params: Promise<{ orderId: string }> }
) {
  if (!hasDatabaseUrl()) {
    return NextResponse.json({ error: 'DATABASE_URL not configured' }, { status: 503 });
  }
  const { orderId } = await context.params;
  if (!/^[0-9a-f-]{36}$/i.test(orderId)) {
    return NextResponse.json({ error: 'Invalid order UUID' }, { status: 400 });
  }

  const sql = getSql();
  try {
    const updated = await sql`
      UPDATE sim_orders
      SET status = 'cancelled', updated_at = NOW()
      WHERE order_id = ${orderId}::UUID
        AND status IN ('open', 'partial')
      RETURNING order_id::TEXT, status, updated_at
    `;
    if (updated.length === 0) {
      return NextResponse.json(
        { error: 'Order not found or already finalized.' },
        { status: 404 }
      );
    }
    metric('loblab.paper_order.cancelled', 1, { outcome: 'success' });
    return NextResponse.json(updated[0]);
  } catch (err) {
    metric('loblab.paper_order.cancelled', 1, { outcome: 'error' });
    return NextResponse.json(
      { error: err instanceof Error ? err.message : 'Failed cancelling order' },
      { status: 500 }
    );
  }
}
