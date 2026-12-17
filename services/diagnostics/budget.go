package main

import (
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"time"
)

const dailyBytes = 512 * 1024
const monthlyBytes = 4 * 1024 * 1024

type usage struct {
	Day       string
	Month     string
	Today     int64
	ThisMonth int64
}

// Reserve before decoding. Charge small uploads at least 1 KiB, and lengthless
// requests at their maximum, so failed requests cannot repeatedly consume the budget.
func (c *collector) reserve(now time.Time, length int64) (bool, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	path := filepath.Join(c.dir, ".upload-budget")
	var used usage
	data, err := os.ReadFile(path)
	if err == nil {
		if err = json.Unmarshal(data, &used); err != nil {
			return false, err
		}
		if used.Today < 0 || used.Today > dailyBytes || used.ThisMonth < 0 || used.ThisMonth > monthlyBytes {
			return false, errors.New("invalid upload budget")
		}
	} else if !errors.Is(err, os.ErrNotExist) {
		return false, err
	}
	day := now.UTC().Format("2006-01-02")
	month := day[:7]
	if used.Day != day {
		used.Day = day
		used.Today = 0
	}
	if used.Month != month {
		used.Month = month
		used.ThisMonth = 0
	}
	if length < 0 {
		length = maxBody
	}
	if length < 1024 {
		length = 1024
	}
	if length > dailyBytes-used.Today || length > monthlyBytes-used.ThisMonth {
		return false, nil
	}
	used.Today += length
	used.ThisMonth += length
	data, err = json.Marshal(used)
	if err != nil {
		return false, err
	}
	tmp := path + ".tmp"
	if err = os.WriteFile(tmp, data, 0600); err != nil {
		return false, err
	}
	if err = os.Rename(tmp, path); err != nil {
		return false, err
	}
	return true, nil
}
