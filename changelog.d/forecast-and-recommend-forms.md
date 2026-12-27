### Added

- Two forms under Model, each found from the palette (`Space`):
  - **Forecast a time series with statsforecast** reads a Parquet file of past values and writes the next periods of each series with prediction intervals. You give the series, time and value columns and how many periods ahead, and pick ARIMA, ETS, Theta or a baseline, or leave the choice to the step.
  - **Recommend items to users with Surprise** reads a Parquet file of users' ratings and writes the top items for each user, and predicted ratings when asked.
  - Each runs when you press Run and needs `uv` installed. Running them needs Brightfield Studio: the Mac App Store edition cannot start Python.

### Fixed

- A list of numbers in an operator's form is saved as numbers. It was saved as text, which arc refused.
- Share no longer refuses a Protocol whose step reads a table named with its schema, such as `silver.reviews`, under an operator that takes a table. It looked for a file of that name.
