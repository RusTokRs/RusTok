
zone = { DATETIME(DATETIME($instant, timeStyle: "medium", timeZone: "Asia/Tokyo", hourCycle: "h23"), timeZone: "UTC") }
inherited = { DATETIME(DATETIME($instant, timeStyle: "short", timeZone: "Asia/Tokyo", hourCycle: "h23")) }
style = { DATETIME(DATETIME($instant), timeStyle: "medium", hourCycle: "h23") }
calendar = { DATETIME(DATETIME($instant, dateStyle: "long", calendar: "buddhist"), calendar: "gregory") }
civil = { DATETIME(DATETIME($civil, dateStyle: "long"), dateStyle: "medium") }
wall-zone = { DATETIME(DATETIME($wall, timeStyle: "medium", timeZone: "Asia/Tokyo", hourCycle: "h23"), timeZone: "UTC") }
missing-time = { DATETIME(DATETIME($civil), timeStyle: "short") }
