// Meeting-room chairs, first in first out: the newest agent sits in the first chair and the others move along
// one; once the table is full, the oldest are pushed off it.
export const CHAIRS = 6;

export function seat<T extends { createdAt: string }>(sessions: T[]): { seats: T[]; off: T[] } {
  const newest = [...sessions].sort((a, b) => b.createdAt.localeCompare(a.createdAt));
  return { seats: newest.slice(0, CHAIRS), off: newest.slice(CHAIRS) };
}
