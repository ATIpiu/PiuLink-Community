package com.limelight.binding.video;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/** Immutable structured snapshot rendered by the stream performance overlay table. */
public final class PerformanceOverlayData {
    public static final class Row {
        public final String label;
        public final String value;
        public final String detail;

        public Row(String label, String value, String detail) {
            this.label = label;
            this.value = value;
            this.detail = detail;
        }
    }

    public final List<Row> rows;

    public final String metrics;

    public PerformanceOverlayData(List<Row> rows) {
        this(rows, "");
    }

    public PerformanceOverlayData(List<Row> rows, String metrics) {
        this.metrics = metrics;
        this.rows = Collections.unmodifiableList(new ArrayList<>(rows));
    }
}