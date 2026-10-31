#!/usr/bin/env node
// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

/**
 * Docker-first responsive + console sweep for the WireGate Dioxus UI.
 *
 * Runs against the image built from Dockerfile.nonroot and served by the real
 * Axum server (normally through the docker-compose dashboard proxy on :6080).
 * It signs in through the actual /signin form, then checks every shell route
 * and every public/error route at the agreed breakpoints.
 *
 * Usage:
 *   cd scripts/ui && npm install
 *   WGD_USER=... WGD_PASS=... npm run sweep
 *
 * Optional:
 *   WG_UI_BASE_URL=https://127.0.0.1:6080
 *   WG_UI_HEADED=1              show Chrome instead of headless
 *   WG_UI_WIDTHS=320,390,...    override the breakpoint list
 *   WG_UI_ROUTES=/settings,...  run a subset (public routes still run)
 */

import { chromium } from 'playwright-core';
import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..', '..');
const outputDir = path.join(repoRoot, 'test-results', 'ui');
const screenshotDir = path.join(outputDir, 'screenshots');

const BASE_URL = (process.env.WG_UI_BASE_URL || 'https://127.0.0.1:6080').replace(/\/+$/, '');
const WIDTHS = (process.env.WG_UI_WIDTHS || '320,390,576,768,992,1440')
    .split(',')
    .map((value) => Number.parseInt(value.trim(), 10))
    .filter((value) => Number.isFinite(value) && value > 0);

const ROUTE_FILTER = (process.env.WG_UI_ROUTES || '')
    .split(',')
    .map((value) => value.trim())
    .filter(Boolean);

const SHELL_ROUTES = [
    { path: '/', label: 'config-list' },
    { path: '/settings', label: 'settings' },
    { path: '/tor-configuration', label: 'tor-configuration' },
    { path: '/tcp-tunnel', label: 'tcp-tunnel' },
    { path: '/ping', label: 'ping' },
    { path: '/traceroute', label: 'traceroute' },
    { path: '/new_configuration', label: 'new-configuration' },
    { path: '/restore_configuration', label: 'restore-configuration' },
    { path: '/system_status', label: 'system-status' },
    { path: '/mesh_network', label: 'mesh-network' },
];

const PUBLIC_ROUTES = [
    { path: '/signin', label: 'signin', waitFor: '#username' },
    // /share and /privacy are server-rendered fallbacks (site.rs), not Dioxus
    // routes: they must still be responsive with the SPA bundle present.
    { path: '/share', label: 'share', waitFor: 'main.shell' },
    { path: '/privacy', label: 'privacy', waitFor: 'main.wrap' },
    { path: '/401', label: '401', waitFor: '.error-page-root' },
    { path: '/403', label: '403', waitFor: '.error-page-root' },
    { path: '/429', label: '429', waitFor: '.error-page-root' },
    { path: '/404', label: '404', waitFor: '.error-page-root' },
];

const errors = [];
const warnings = [];
const steps = [];

function stepError(step, message) {
    errors.push({ step, message });
}

function stepWarning(step, message) {
    warnings.push({ step, message });
}

function safeName(value) {
    return value.replace(/[^a-zA-Z0-9._-]+/g, '_').replace(/^_+|_+$/g, '') || 'root';
}

async function readDotEnv() {
    try {
        const raw = await fs.readFile(path.join(repoRoot, '.env'), 'utf8');
        const values = {};
        for (const line of raw.split(/\r?\n/)) {
            const match = line.match(/^\s*([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*)\s*$/);
            if (!match) continue;
            values[match[1]] = match[2].replace(/^(['"])(.*)\1$/, '$2');
        }
        return values;
    } catch {
        return {};
    }
}

async function newPage(context, label) {
    const page = await context.newPage();
    let currentStep = label;

    page.on('console', (message) => {
        if (message.type() !== 'error') return;
        const text = message.text();
        if (/Content Security Policy|Refused to (evaluate|execute|load|apply)/i.test(text)) {
            stepError(currentStep, `CSP violation: ${text}`);
        } else {
            stepError(currentStep, `console error: ${text}`);
        }
    });
    page.on('pageerror', (error) => {
        stepError(currentStep, `page error: ${error.message}`);
    });
    page.on('requestfailed', (request) => {
        const failure = request.failure()?.errorText || 'unknown';
        if (failure.includes('ERR_ABORTED')) return;
        if (/favicon\.ico$/.test(request.url())) return;
        stepError(currentStep, `request failed: ${request.method()} ${request.url()} (${failure})`);
    });
    page.on('response', (response) => {
        const status = response.status();
        if (status < 500) return;
        stepError(currentStep, `HTTP ${status}: ${response.request().method()} ${response.url()}`);
    });

    return page;
}

async function waitForApp(page, waitFor) {
    const selector = waitFor || 'main';
    await page.waitForSelector(selector, { state: 'visible', timeout: 30000 });
    // Dioxus renders the shell immediately and fills data asynchronously.
    await page.waitForTimeout(1200);
}

async function login(page, username, password) {
    await page.goto(`${BASE_URL}/signin`, { waitUntil: 'domcontentloaded', timeout: 45000 });
    await page.waitForSelector('#username', { state: 'visible', timeout: 30000 });

    await page.locator('#username').fill(username);
    await page.locator('#password').fill(password);
    await page.locator('button[type="submit"]').click();

    await page.waitForURL((url) => !url.pathname.includes('/signin'), { timeout: 45000 });
    await page.waitForSelector('#sidebarMenu', { state: 'visible', timeout: 30000 });
    await page.waitForTimeout(800);

    const pathname = new URL(page.url()).pathname;
    if (pathname === '/signin') {
        const alert = await page.locator('[role="alert"]').first().textContent().catch(() => null);
        throw new Error(`sign-in did not leave /signin${alert ? `: ${alert.trim()}` : ''}`);
    }
    return pathname;
}

async function discoverConfiguration(page) {
    const result = await page.evaluate(async () => {
        const response = await fetch('/api/getConfigurations', { credentials: 'same-origin' });
        const body = await response.json().catch(() => null);
        const data = body?.data;
        const list = Array.isArray(data) ? data : Array.isArray(data?.configurations) ? data.configurations : [];
        return {
            status: response.status,
            names: list.map((item) => item?.Name ?? item?.name).filter(Boolean),
        };
    });
    if (result.status !== 200) {
        throw new Error(`authenticated GET /api/getConfigurations returned HTTP ${result.status}`);
    }
    if (!result.names.length) {
        return null;
    }
    return result.names.includes('GUESTS') ? 'GUESTS' : result.names[0];
}

async function measurePage(page) {
    return page.evaluate(() => {
        const root = document.documentElement;
        const main = document.querySelector('main');
        const viewport = window.innerWidth;
        const width = (element) => Math.round(element.getBoundingClientRect().width * 10) / 10;
        const describe = (element) => {
            const id = element.id ? `#${element.id}` : '';
            const classes = element.classList.length
                ? `.${Array.from(element.classList).slice(0, 3).join('.')}`
                : '';
            return `${element.tagName.toLowerCase()}${id}${classes}`;
        };
        const offenders = [];
        if (main) {
            for (const element of document.body.querySelectorAll('*')) {
                if (offenders.length >= 12) break;
                const style = getComputedStyle(element);
                if (style.display === 'none' || style.visibility === 'hidden' || Number(style.opacity) === 0) {
                    continue;
                }
                if (element.closest('[aria-hidden="true"]')) continue;
                const rect = element.getBoundingClientRect();
                if (rect.width < 1 || rect.height < 1) continue;
                const scrollsHorizontally = ['auto', 'scroll'].includes(style.overflowX);
                if (scrollsHorizontally) continue;
                if (rect.right > viewport + 1 || rect.left < -1) {
                    offenders.push({
                        element: describe(element),
                        left: Math.round(rect.left),
                        right: Math.round(rect.right),
                        width: Math.round(rect.width),
                    });
                }
            }
        }
        // Detect text painted on top of other text. A flex item without
        // min-width: 0 (or a table cell that refuses to shrink) can overlap a
        // neighbour even when the page has no document/main overflow.
        const textOverlaps = [];
        if (main) {
            const leaves = [];
            const collect = (parent) => {
                for (const element of parent.children) {
                    if (element.children.length === 0) {
                        const text = (element.textContent || '').trim();
                        if (text.length < 2) continue;
                        if (element.closest('[aria-hidden="true"], .visually-hidden, .sr-only')) continue;
                        if (!element.getClientRects().length) continue;
                        const style = getComputedStyle(element);
                        if (style.display === 'none' || style.visibility === 'hidden') continue;
                        const rawRect = element.getBoundingClientRect();
                        let rect = {
                            left: rawRect.left,
                            top: rawRect.top,
                            right: rawRect.right,
                            bottom: rawRect.bottom,
                        };
                        // A nowrap child can report a rect wider than the
                        // `overflow: hidden` flex item that paints it. Clip to
                        // every clipping ancestor before comparing text boxes.
                        for (let ancestor = element.parentElement; ancestor && ancestor !== document.body; ancestor = ancestor.parentElement) {
                            const ancestorStyle = getComputedStyle(ancestor);
                            if (!/(hidden|clip|auto|scroll)/.test(`${ancestorStyle.overflowX} ${ancestorStyle.overflowY}`)) {
                                continue;
                            }
                            const ancestorRect = ancestor.getBoundingClientRect();
                            rect = {
                                left: Math.max(rect.left, ancestorRect.left),
                                top: Math.max(rect.top, ancestorRect.top),
                                right: Math.min(rect.right, ancestorRect.right),
                                bottom: Math.min(rect.bottom, ancestorRect.bottom),
                            };
                        }
                        if (rect.right - rect.left < 2 || rect.bottom - rect.top < 2) continue;
                        leaves.push({ element, text, rect });
                    } else {
                        collect(element);
                    }
                }
            };
            collect(main);

            for (let i = 0; i < leaves.length && textOverlaps.length < 8; i += 1) {
                for (let j = i + 1; j < leaves.length && textOverlaps.length < 8; j += 1) {
                    const first = leaves[i];
                    const second = leaves[j];
                    const a = first.rect;
                    const b = second.rect;
                    const intersectionWidth =
                        Math.max(0, Math.min(a.right, b.right) - Math.max(a.left, b.left));
                    const intersectionHeight =
                        Math.max(0, Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top));
                    const intersection = intersectionWidth * intersectionHeight;
                    if (intersection <= 0) continue;
                    const aArea = (a.right - a.left) * (a.bottom - a.top);
                    const bArea = (b.right - b.left) * (b.bottom - b.top);
                    const smaller = Math.min(aArea, bArea);
                    if (intersection < smaller * 0.35) continue;
                    const aContainsB =
                        a.left <= b.left + 1 && a.top <= b.top + 1 && a.right >= b.right - 1 && a.bottom >= b.bottom - 1;
                    const bContainsA =
                        b.left <= a.left + 1 && b.top <= a.top + 1 && b.right >= a.right - 1 && b.bottom >= a.bottom - 1;
                    if (aContainsB || bContainsA) continue;
                    textOverlaps.push({
                        first: `${describe(first.element)} "${first.text.slice(0, 48)}"`,
                        second: `${describe(second.element)} "${second.text.slice(0, 48)}"`,
                    });
                }
            }
        }

        return {
            viewport,
            documentScrollWidth: root.scrollWidth,
            documentOverflow: root.scrollWidth > viewport + 1,
            main: main
                ? {
                      clientWidth: main.clientWidth,
                      scrollWidth: main.scrollWidth,
                      overflow: main.scrollWidth > main.clientWidth + 1,
                      width: width(main),
                  }
                : null,
            offenders,
            textOverlaps,
            title: document.title,
            bodyText: (document.body.innerText || '').slice(0, 160),
        };
    });
}

async function capture(page, label, width) {
    const file = path.join(screenshotDir, `${safeName(label)}-${width}.png`);
    await page.screenshot({ path: file, fullPage: true, animations: 'disabled' });
    return path.relative(repoRoot, file);
}

async function sweepRoute(page, route, width, step) {
    await page.setViewportSize({ width, height: width <= 576 ? 844 : 1000 });
    await page.goto(`${BASE_URL}${route.path}`, { waitUntil: 'domcontentloaded', timeout: 45000 });
    await waitForApp(page, route.waitFor);
    const measurement = await measurePage(page);
    const screenshot = await capture(page, route.label, width);
    const record = {
        step,
        path: route.path,
        label: route.label,
        width,
        screenshot,
        ...measurement,
    };
    steps.push(record);

    if (measurement.documentOverflow) {
        stepError(
            step,
            `document scrollWidth ${measurement.documentScrollWidth} > viewport ${measurement.viewport}` +
                (measurement.offenders.length
                    ? `; offenders: ${measurement.offenders
                          .map((item) => `${item.element}[${item.left},${item.right}]`)
                          .join(', ')}`
                    : ''),
        );
    }
    if (measurement.main?.overflow) {
        stepError(
            step,
            `main scrollWidth ${measurement.main.scrollWidth} > clientWidth ${measurement.main.clientWidth}`,
        );
    }
    if (measurement.textOverlaps?.length) {
        stepError(
            step,
            `overlapping text: ${measurement.textOverlaps
                .map((overlap) => `${overlap.first} <-> ${overlap.second}`)
                .join('; ')}`,
        );
    }
    if (!measurement.title) {
        stepWarning(step, 'document title is empty');
    }
    return record;
}

async function testDrawer(context, baseStep) {
    const page = await newPage(context, `${baseStep} drawer`);
    try {
        for (const width of WIDTHS.filter((value) => value < 768)) {
            const step = `${baseStep} drawer @${width}`;
            await page.setViewportSize({ width, height: 844 });
            await page.goto(`${BASE_URL}/`, { waitUntil: 'domcontentloaded' });
            await waitForApp(page);

            const toggle = page.locator('.navbar-toggle-btn');
            if (!(await toggle.isVisible())) {
                stepError(step, `mobile menu button is not visible at ${width}px`);
                continue;
            }

            const sidebar = page.locator('.navbar-container');
            if (await sidebar.isVisible()) {
                stepError(step, 'mobile drawer is visible before pressing the menu button');
            }

            await toggle.click();
            await page.waitForTimeout(500);
            if (!(await sidebar.isVisible())) {
                stepError(step, 'mobile drawer did not open');
                continue;
            }
            if (!(await sidebar.evaluate((element) => element.classList.contains('active')))) {
                stepError(step, 'mobile drawer opened without the active class');
            }

            await page.screenshot({
                path: path.join(screenshotDir, `drawer-open-${width}.png`),
                animations: 'disabled',
            });

            const drawerGeometry = await page.evaluate(() => {
                const container = document.querySelector('.navbar-container');
                const menu = document.querySelector('#sidebarMenu');
                const signOut = document.querySelector('.sign-out-link');
                if (!container || !menu) return null;
                const rect = container.getBoundingClientRect();
                const menuStyle = getComputedStyle(menu);
                return {
                    rect: {
                        left: Math.round(rect.left),
                        right: Math.round(rect.right),
                        top: Math.round(rect.top),
                        bottom: Math.round(rect.bottom),
                    },
                    viewport: { width: window.innerWidth, height: window.innerHeight },
                    menuClientWidth: menu.clientWidth,
                    menuScrollWidth: menu.scrollWidth,
                    menuOverflowY: menuStyle.overflowY,
                    signOutPresent: Boolean(signOut),
                };
            });
            if (!drawerGeometry) {
                stepError(step, 'could not measure the open drawer');
                continue;
            }
            if (
                drawerGeometry.rect.left < -1 ||
                drawerGeometry.rect.right > drawerGeometry.viewport.width + 1 ||
                drawerGeometry.rect.bottom > drawerGeometry.viewport.height + 1
            ) {
                stepError(step, `open drawer escapes the viewport: ${JSON.stringify(drawerGeometry.rect)}`);
            }
            if (drawerGeometry.menuScrollWidth > drawerGeometry.menuClientWidth + 1) {
                stepError(
                    step,
                    `open drawer scrolls horizontally (${drawerGeometry.menuScrollWidth} > ${drawerGeometry.menuClientWidth})`,
                );
            }
            if (!drawerGeometry.signOutPresent) {
                stepError(step, 'drawer is missing the sign-out entry');
            } else {
                await page.locator('.sign-out-link').scrollIntoViewIfNeeded();
                if (!(await page.locator('.sign-out-link').isVisible())) {
                    stepError(step, 'sign-out entry is not reachable inside the open drawer');
                }
            }

            await page.locator('.navbar-container a', { hasText: 'Settings' }).first().click();
            await page.waitForURL((url) => url.pathname === '/settings', { timeout: 15000 });
            await page.waitForTimeout(500);
            if (await sidebar.isVisible()) {
                stepError(step, 'mobile drawer stayed open after navigation');
            }
        }
    } catch (error) {
        stepError(`${baseStep} drawer`, error.message);
    } finally {
        await page.close();
    }
}

async function testTabletSidebar(context, baseStep) {
    const page = await newPage(context, `${baseStep} tablet`);
    try {
        await page.setViewportSize({ width: 768, height: 1000 });
        await page.goto(`${BASE_URL}/`, { waitUntil: 'domcontentloaded' });
        await waitForApp(page);

        const geometry = await page.evaluate(() => {
            const sidebar = document.querySelector('.navbar-container');
            const toggle = document.querySelector('.navbar-toggle-btn');
            const main = document.querySelector('main');
            if (!sidebar || !toggle || !main) return null;
            const sidebarRect = sidebar.getBoundingClientRect();
            return {
                sidebarDisplay: getComputedStyle(sidebar).display,
                sidebarWidth: sidebarRect.width,
                sidebarLeft: sidebarRect.left,
                toggleDisplay: toggle.getClientRects().length === 0 ? 'none' : getComputedStyle(toggle).display,
                mainLeft: main.getBoundingClientRect().left,
                mainWidth: main.getBoundingClientRect().width,
                viewport: window.innerWidth,
            };
        });

        if (!geometry) {
            stepError(`${baseStep} tablet`, 'could not measure the 768px shell');
            return;
        }
        if (geometry.sidebarDisplay === 'none') {
            stepError(`${baseStep} tablet`, 'sidebar is hidden at 768px instead of static');
        }
        if (geometry.toggleDisplay !== 'none') {
            stepError(`${baseStep} tablet`, 'mobile menu button is still visible at 768px');
        }
        if (geometry.sidebarWidth < geometry.viewport * 0.2 || geometry.sidebarWidth > geometry.viewport * 0.3) {
            stepError(
                `${baseStep} tablet`,
                `sidebar is ${Math.round(geometry.sidebarWidth)}px wide at 768px; expected the 25% tablet column`,
            );
        }
        if (geometry.mainLeft < geometry.sidebarWidth - 2) {
            stepError(`${baseStep} tablet`, 'main content does not sit beside the static 768px sidebar');
        }
    } catch (error) {
        stepError(`${baseStep} tablet`, error.message);
    } finally {
        await page.close();
    }
}

async function main() {
    const dotenv = await readDotEnv();
    const username = process.env.WGD_USER || dotenv.WGD_USER;
    const password = process.env.WGD_PASS || dotenv.WGD_PASS;
    if (!username || !password) {
        throw new Error('WGD_USER and WGD_PASS must be set in the environment or .env');
    }

    await fs.rm(screenshotDir, { recursive: true, force: true });
    await fs.mkdir(screenshotDir, { recursive: true });

    const browser = await chromium.launch({
        channel: 'chrome',
        headless: process.env.WG_UI_HEADED !== '1',
        args: ['--ignore-certificate-errors'],
    });

    let configName = null;
    try {
        const context = await browser.newContext({
            ignoreHTTPSErrors: true,
            viewport: { width: 1440, height: 1000 },
            deviceScaleFactor: 1,
        });
        const page = await newPage(context, 'sign-in');
        const landed = await login(page, username, password);
        console.log(`signed in through the UI; landed on ${landed}`);

        configName = await discoverConfiguration(page);
        if (!configName) {
            stepWarning('setup', 'no WireGuard configuration found; per-configuration routes were skipped');
        } else {
            console.log(`configuration under test: ${configName}`);
            SHELL_ROUTES.push(
                { path: `/configuration/${encodeURIComponent(configName)}`, label: `configuration-${configName}` },
                {
                    path: `/configuration/${encodeURIComponent(configName)}/peers`,
                    label: `configuration-${configName}-peers`,
                },
            );
        }

        const selectedShellRoutes = ROUTE_FILTER.length
            ? SHELL_ROUTES.filter((route) => ROUTE_FILTER.includes(route.path) || ROUTE_FILTER.includes(route.label))
            : SHELL_ROUTES;

        for (const width of WIDTHS) {
            for (const route of selectedShellRoutes) {
                const step = `${route.path} @${width}`;
                try {
                    await sweepRoute(page, route, width, step);
                    console.log(`ok  ${step}`);
                } catch (error) {
                    stepError(step, error.message);
                    console.log(`ERR ${step}: ${error.message}`);
                }
            }
        }

        await testDrawer(context, 'shell');
        await testTabletSidebar(context, 'shell');
        await page.close();
        await context.close();

        const publicContext = await browser.newContext({
            ignoreHTTPSErrors: true,
            viewport: { width: 1440, height: 1000 },
            deviceScaleFactor: 1,
        });
        const publicPage = await newPage(publicContext, 'public routes');
        for (const width of WIDTHS) {
            for (const route of PUBLIC_ROUTES) {
                const step = `${route.path} @${width} (public)`;
                try {
                    await sweepRoute(publicPage, route, width, step);
                    console.log(`ok  ${step}`);
                } catch (error) {
                    stepError(step, error.message);
                    console.log(`ERR ${step}: ${error.message}`);
                }
            }
        }
        await publicPage.close();
        await publicContext.close();
    } finally {
        await browser.close();
    }

    const report = {
        generatedAt: new Date().toISOString(),
        baseUrl: BASE_URL,
        widths: WIDTHS,
        configuration: configName,
        passed: errors.length === 0,
        errorCount: errors.length,
        warningCount: warnings.length,
        errors,
        warnings,
        steps,
    };
    await fs.writeFile(path.join(outputDir, 'report.json'), `${JSON.stringify(report, null, 2)}\n`);
    await fs.writeFile(
        path.join(outputDir, 'summary.txt'),
        [
            `WireGate Docker UI sweep`,
            `base: ${BASE_URL}`,
            `widths: ${WIDTHS.join(', ')}`,
            `configuration: ${configName || '(none)'}`,
            `steps: ${steps.length}`,
            `errors: ${errors.length}`,
            `warnings: ${warnings.length}`,
            '',
            ...errors.map((error) => `ERROR ${error.step}: ${error.message}`),
            ...warnings.map((warning) => `WARN  ${warning.step}: ${warning.message}`),
            '',
        ].join('\n'),
    );

    for (const warning of warnings.slice(0, 20)) {
        console.log(`WARN ${warning.step}: ${warning.message}`);
    }
    for (const error of errors) {
        console.error(`ERROR ${error.step}: ${error.message}`);
    }
    console.log(
        `\n${steps.length} page checks; ${errors.length} error(s), ${warnings.length} warning(s).\n` +
            `report: ${path.relative(repoRoot, path.join(outputDir, 'report.json'))}\n` +
            `screenshots: ${path.relative(repoRoot, screenshotDir)}`,
    );

    process.exit(errors.length === 0 ? 0 : 1);
}

main().catch((error) => {
    console.error(error);
    process.exit(2);
});
