/** Commands whose title, id or binding contains every word of the query. */
export function filterCommands<T extends { title: string; id: string; binding: string }>(
  items: T[],
  query: string,
): T[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean)
  return items.filter((item) => {
    const text = `${item.title} ${item.id} ${item.binding}`.toLowerCase()
    return words.every((word) => text.includes(word))
  })
}
