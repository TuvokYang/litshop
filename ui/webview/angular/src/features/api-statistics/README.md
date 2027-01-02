# API statistics dialog

Use the verified owner's snapshot, exact loaded history and optional selected
coordinator in projectApiStatistics(snapshot, history, coordinator, locale).
It reuses the original pure taskHeaderMetrics, compactHeaderUsage and
binApiHistory; history must match task attempt or coordinator main revision.
Current provider counters and balances are summary data, never fabricated
historical points. The header consumer can bind projection.compact.join('  ')
and projection.tooltip for the original compact metric/hover semantics.

```html
<lit-api-statistics
 [projection]="verifiedStatisticsProjection"
 [(open)]="statisticsVisible"
 [pane]="conversationPaneElement"
 [canRefresh]="hasActualRefreshCapability"
 (refresh)="refreshExactOwnerHistory()"
/>
```

The owner retains actual scope and dispatches refresh only when supported.
Standard lit-modal owns native modality, focus, backdrop and Escape. The new
opt-in statistics preset preserves the original 590×530 maximum, compact title
and SVG chart styling. The actual pane and measured dialog bounds determine
both center axes, keeping 12px viewport clearance. The existing
static/api-statistics.css is required. No global changes apply to other modal
presets.

The store projects all chart geometry, labels, units, gaps, rates, legend state,
hover and range changes, while Angular binds SVG elements with stable keys.
Missing values are gaps, explicit zero is real, incomplete history is labeled,
and rates retain the original observed-denominator calculation. Tests cover
the exact existing pure aggregation, Angular SVG and controls/hover, scope
loss, optional refresh and modal anchor. Actual native top layer/focus trap
and physical chart layout still need the workbench's browser acceptance.
