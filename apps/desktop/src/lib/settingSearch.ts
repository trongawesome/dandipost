// Finds settings by what a person types: the name counts most, then the short
// line, the value and the section's old name, then the longer explanation. The
// words are the interface's own, so it works in every language.

export interface Searchable<Id extends string = string> {
  id: Id;
  name: string;
  /** The line under the name, the value, and other names it goes by. */
  near: string;
  /** The explanation, which the row doesn't show. */
  help: string;
}

const plain = (s: string) => s.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

/** In scripts that put spaces between words a word is matched from its start ("ai" is not in "email"); in others, anywhere. */
const has = (text: string, word: string) =>
  /^[\p{Script=Latin}\p{Script=Cyrillic}\d]/u.test(word) ? text.split(/[^\p{L}\p{N}.]+/u).some((x) => x.startsWith(word)) : text.includes(word);

/** The settings that match every word, best first; when none does, those that match most of them. */
export function findSettings<Id extends string>(settings: Searchable<Id>[], query: string): Id[] {
  const words = plain(query).split(/\s+/).filter(Boolean);
  const scored = settings.map(({ id, name, near, help }) => {
    const [n, l, h] = [name, near, help].map(plain);
    const points = words.map((w) => (has(n, w) ? 5 : has(l, w) ? 3 : has(h, w) ? 1 : 0));
    return { id, hits: points.filter(Boolean).length, score: points.reduce<number>((a, b) => a + b, 0) };
  });
  const most = Math.max(0, ...scored.map((s) => s.hits));
  if (!most) return [];
  return scored
    .filter((s) => s.hits === most)
    .sort((a, b) => b.score - a.score)
    .map((s) => s.id);
}
