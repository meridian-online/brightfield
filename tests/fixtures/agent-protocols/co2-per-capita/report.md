<!-- guard: every_g7_below_1990 -->
Every G7 country emits less CO2 per person than it did in 1990, while China's per-capita emissions changed by {{ measures.co2_headline.china_change_pct | +.1pp }} (from {{ measures.co2_headline.china_t_1990 | .2f }} to {{ measures.co2_headline.china_t_latest | .2f }} tonnes) and India's changed by {{ measures.co2_headline.india_change_pct | +.1pp }} (from {{ measures.co2_headline.india_t_1990 | .2f }} to {{ measures.co2_headline.india_t_latest | .2f }} tonnes) through {{ measures.co2_headline.latest_year | year }} (`co2_per_capita_change`).
<!-- /guard -->

{{ tables.co2_per_capita_change[0].country }} fell furthest, from {{ tables.co2_per_capita_change[0].t1990 | .2f }} to {{ tables.co2_per_capita_change[0].t_latest | .2f }} tonnes per person ({{ tables.co2_per_capita_change[0].change_pct | +.1pp }}), followed by {{ tables.co2_per_capita_change[1].country }} ({{ tables.co2_per_capita_change[1].change_pct | +.1pp }}) and {{ tables.co2_per_capita_change[2].country }} ({{ tables.co2_per_capita_change[2].change_pct | +.1pp }}). At the other end of the G7, {{ tables.co2_per_capita_change[country="Japan"].country }} ({{ tables.co2_per_capita_change[country="Japan"].change_pct | +.1pp }}) and {{ tables.co2_per_capita_change[country="Canada"].country }} ({{ tables.co2_per_capita_change[country="Canada"].change_pct | +.1pp }}) moved least relative to 1990.

![](panels/co2_per_capita_change_pct.yaml)

{{ table("co2_per_capita_change", cols="country,t1990,t_latest,change_pct,peak_year") }}

In {{ measures.co2_headline.latest_year | year }}, the United States ({{ tables.co2_per_capita_change[country="United States"].t_latest | .2f }} t) and Canada ({{ tables.co2_per_capita_change[country="Canada"].t_latest | .2f }} t) still emit more per person than China ({{ tables.co2_per_capita_change[country="China"].t_latest | .2f }} t), while India stands at {{ tables.co2_per_capita_change[country="India"].t_latest | .2f }} t. Peak years span from {{ tables.co2_per_capita_change[country="Germany"].peak_year | year }} in Germany and {{ tables.co2_per_capita_change[country="United Kingdom"].peak_year | year }} in the United Kingdom to {{ tables.co2_per_capita_change[country="Japan"].peak_year | year }} in Japan (`co2_per_capita_change`).

![](panels/co2_per_capita_since_1990.yaml)

Caveats:

- The measure is OWID's `co2_per_capita`: territorial (production-based) CO2 from fossil fuels and industry, excluding land-use change and other greenhouse gases. Emissions embodied in imports count against the producing country, so this measure flatters net importers such as the UK and the US relative to China. The OWID file also carries `consumption_co2_per_capita` if you want to see how much that changes the picture.
- {{ measures.co2_headline.latest_year | year }} is the latest year, and the most recent year's values are usually preliminary and may be revised.
- The fetch reads OWID's `master` branch with no pinned checksum, so re-running the Protocol later may pick up revised figures.
- Data quality was good: {{ measures.co2_headline.clean_rows | int }} rows across the nine countries from 1990 to {{ measures.co2_headline.latest_year | year }} out of {{ measures.co2_headline.raw_rows | int }} rows in `raw_owid_co2`.
- Countries are matched on ISO code (CAN, FRA, DEU, ITA, JPN, GBR, USA, CHN, IND), so OWID's regional aggregates cannot slip in.

Next steps: add consumption-based per-capita CO2 alongside the territorial figure, since that is the comparison most likely to narrow the gap between the G7 and China. Pin the fetch with a `sha256` if you want this exact snapshot to be reproducible.
