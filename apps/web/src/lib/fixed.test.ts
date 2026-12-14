import assert from 'node:assert/strict';
import test from 'node:test';
import {
  computeMicrostructure,
  formatScaled1e8,
  parseScaled1e8,
  simulateOrderAgainstBook,
  type BookLevel,
} from './fixed.ts';

function level(price: string, qty: string, cum = 0): BookLevel {
  return {
    priceScaled: parseScaled1e8(price).toString(),
    qtyScaled: parseScaled1e8(qty).toString(),
    price: Number(price),
    qty: Number(qty),
    cumulativeQty: cum,
  };
}

test('parseScaled1e8 and formatScaled1e8 preserve exact 8-decimal precision', () => {
  const price = parseScaled1e8('65351.25000001');
  assert.equal(price, 6535125000001n);
  assert.equal(formatScaled1e8(price, 8), '65351.25000001');
  assert.equal(formatScaled1e8(price, 2), '65351.25');
  assert.throws(() => parseScaled1e8('-1.0'));
  assert.throws(() => parseScaled1e8('1.123456789'));
});

test('computeMicrostructure computes exact spread, microprice, and OBI', () => {
  const bids = [level('100.00', '3.0', 3), level('99.00', '1.0', 4)];
  const asks = [level('101.00', '1.0', 1), level('102.00', '3.0', 4)];
  const m = computeMicrostructure(bids, asks);
  assert.ok(m);
  assert.equal(m.bestBid, 100);
  assert.equal(m.bestAsk, 101);
  assert.equal(m.midPrice, 100.5);
  assert.equal(m.spread, 1);
  // microprice = (100 * 1 + 101 * 3) / 4 = 100.75
  assert.ok(Math.abs(m.microprice - 100.75) < 1e-9);
  assert.ok(Math.abs(m.obiL1 - 0.5) < 1e-9);
  assert.ok(Math.abs(m.obiL3 - 0) < 1e-9);
});

test('simulateOrderAgainstBook enforces limit, IOC, and FOK invariants', () => {
  const bids = [level('100.00', '2.0')];
  const asks = [level('101.00', '1.0'), level('102.00', '2.0')];

  // Partial buy limit at 101.00 for 2.5 units takes 1.0 @ 101 and rests remaining 1.5
  const limitPartial = simulateOrderAgainstBook({
    side: 'buy',
    orderType: 'limit',
    qtyScaled: parseScaled1e8('2.5'),
    limitPriceScaled: parseScaled1e8('101.00'),
    feeBps: 10,
    bids,
    asks,
  });
  assert.equal(limitPartial.status, 'partial');
  assert.equal(limitPartial.filledQtyScaled, parseScaled1e8('1.0').toString());
  assert.equal(limitPartial.fills.length, 1);

  // FOK buy limit at 101.00 for 2.0 rejects atomically (only 1.0 available <= 101)
  const fokReject = simulateOrderAgainstBook({
    side: 'buy',
    orderType: 'fok',
    qtyScaled: parseScaled1e8('2.0'),
    limitPriceScaled: parseScaled1e8('101.00'),
    feeBps: 10,
    bids,
    asks,
  });
  assert.equal(fokReject.status, 'rejected');
  assert.equal(fokReject.fills.length, 0);

  // IOC buy limit at 101.00 for 2.0 fills 1.0 and cancels remainder
  const iocPartial = simulateOrderAgainstBook({
    side: 'buy',
    orderType: 'ioc',
    qtyScaled: parseScaled1e8('2.0'),
    limitPriceScaled: parseScaled1e8('101.00'),
    feeBps: 10,
    bids,
    asks,
  });
  assert.equal(iocPartial.status, 'cancelled');
  assert.equal(iocPartial.filledQtyScaled, parseScaled1e8('1.0').toString());
  assert.equal(iocPartial.fills.length, 1);
});
