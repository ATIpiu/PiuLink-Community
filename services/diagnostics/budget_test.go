package main

import (
	"testing"
	"time"
)

func TestTrafficBudgetSurvivesRestartAndRollsOverUTC(t *testing.T) {
	dir := t.TempDir()
	now := time.Date(2026, 1, 2, 0, 0, 0, 0, time.UTC)
	for day := 0; day < monthlyBytes/dailyBytes; day++ {
		current := now.AddDate(0, 0, day)
		for n := 0; n < dailyBytes/maxBody; n++ {
			restarted := &collector{dir: dir}
			if ok, err := restarted.reserve(current, -1); !ok || err != nil {
				t.Fatalf("day %d: %v", day, err)
			}
		}
		c := &collector{dir: dir}
		if ok, err := c.reserve(current, 1); ok || err != nil {
			t.Fatal("daily cap")
		}
	}
	c := &collector{dir: dir}
	if ok, err := c.reserve(now.AddDate(0, 0, 10), 50); ok || err != nil {
		t.Fatal("monthly cap")
	}
	if ok, err := c.reserve(now.AddDate(0, 1, 0), 50); !ok || err != nil {
		t.Fatal("monthly reset")
	}
}
