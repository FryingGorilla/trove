// A copy of something the server has, which you change here at once while it is
// still being written. An answer that was asked for before a change was through
// says what was: taken, it would undo the change for a moment. So it is thrown
// away, and asked for again once everything is written.
export function mirror(ask, take) {
  const works = new Set();
  let wanted = 0;
  let loading = null;

  async function run() {
    try {
      for (;;) {
        await Promise.allSettled(works);
        const asked = wanted;
        const answer = await ask();
        if (!works.size && asked === wanted) return take(answer);
      }
    } finally {
      loading = null;
    }
  }

  return {
    load() {
      wanted++;
      return (loading ??= run());
    },
    async change(work) {
      const mine = work();
      works.add(mine);
      try {
        return await mine;
      } finally {
        works.delete(mine);
        wanted++;
      }
    },
  };
}
