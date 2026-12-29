# Check publication dates in saved feeds

Use `news-check` to review local JSON Feed 1.1, RSS 2.0 or Atom files. A weekly check might include a publisher feed and a community digest.

```text
modelprepper news-check --feed publisher.xml --feed digest.json --stale-days 7 --json
```

## Check coverage first

`feeds_without_recent_items` counts each input without a usable publication date in the review window. This includes unavailable, oversized and malformed inputs, empty feeds, and feeds containing only old, undated or future entries. `unavailable_feed_count` is a subset. Check each feed's `retrieval_outcome`, `item_count` and `freshness` to distinguish a missing file from a quiet source.

For example, a digest of 34 distinct stories without publication dates has zero stale items, 34 unknown dates and one feed without recent items. Obtain dated evidence from the original sources before drawing conclusions about recency.

## Read the dates

The CLI compares the reported calendar day with the UTC reference day. It does not convert article timestamps between time zones. The default window is 30 days.

| `freshness` | Meaning |
| --- | --- |
| `recent` | Published on or before the reference day, up to and including the age set by `--stale-days`. |
| `stale` | Older than the window. The compatibility field `stale` is true only here. |
| `future` | Dated after the reference day. Check the source date and local clock. |
| `unknown` | No usable publication day. |

JSON `date_published`, RSS `pubDate` and Atom `published` supply publication dates. JSON `date_modified` and Atom `updated` appear separately as `modified_date` on citations. An edit alone cannot establish publication age.

For repeated stories, the newest usable publication date on or before the reference day wins, regardless of input order. If there is no such date, a future date takes precedence over an unknown date. Feed freshness uses the same rule across its entries. Inspect individual citations for conflicting dates. The report's `stale_item_count`, `unknown_date_item_count` and `future_date_item_count` count deduplicated stories.

The command reads saved copies offline. A recent article cannot establish that a feed was just retrieved, that a publisher removed a model or that a transfer is authorized. See the [input limits and review boundaries](contracts.md).
