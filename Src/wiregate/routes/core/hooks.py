"""
Config Table Hook (PreUp/PostUp/PreDown/PostDown) endpoints.

Extracted from core_api.py: lines 1481-1878.
"""
import os
import logging
import asyncio
import aiofiles
from typing import Dict, Any, Optional

from fastapi import APIRouter, Depends

from ...models.responses import StandardResponse
from ...modules.Core import Configurations, DashboardConfig, Configuration
from ...modules.Security.RouteDependencies import require_authentication
from ...modules.Security.HookScriptValidator import validate_hook_script
from ._error_handler import handle_errors

logger = logging.getLogger('wiregate')

router = APIRouter()


# ============================================================================
# IPTables Script Management
# ============================================================================

# Map config hook key to script filename (for create-when-empty)
_SCRIPT_TYPE_TO_FILENAME = {
    'PreUp': 'preup.sh',
    'PostUp': 'postup.sh',
    'PreDown': 'predown.sh',
    'PostDown': 'postdown.sh',
}


async def _create_and_persist_hook_script(
    config: Configuration,
    script_type: str,
    script_content: str,
) -> tuple[bool, str, Optional[str]]:
    """Create a new hook script file when none exists, set config attribute, and persist to .conf.
    Returns (success, message, path_or_none)."""
    script_filename = _SCRIPT_TYPE_TO_FILENAME.get(script_type)
    if not script_filename:
        return False, f"Unknown script type: {script_type}", None

    # Validate script content before writing to disk.
    iptables_dir = DashboardConfig.GetConfig("Server", "iptable_rules_path")[1]
    ok, reason, line_no = validate_hook_script(script_content, iptables_dir)
    if not ok:
        return False, f"Script validation failed: {reason}", None

    config_script_dir = os.path.join(iptables_dir, config.Name)
    try:
        os.makedirs(config_script_dir, exist_ok=True)
    except OSError as e:
        return False, f"Failed to create script directory: {str(e)}", None
    script_path = os.path.join(config_script_dir, script_filename)
    try:
        async with aiofiles.open(script_path, 'w') as f:
            content = script_content if script_content.strip() else "#!/bin/bash\n\n"
            await f.write(content)
        os.chmod(script_path, 0o755)
    except (OSError, IOError) as e:
        return False, f"Failed to write script file: {str(e)}", None
    setattr(config, script_type, script_path)
    success, msg = await asyncio.to_thread(
        config.updateConfigurationSettings,
        {script_type: script_path},
    )
    if not success:
        return False, msg or "Failed to persist configuration", None
    return True, "", script_path


@router.post('/getConfigTablesPreUp', response_model=StandardResponse)
async def get_config_tables_preup(
    script_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get PreUp iptables script"""
    configurationName = script_data.get('configurationName')
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    script_paths = Configurations[configurationName].getPreUp()
    
    if not script_paths:
        return StandardResponse(
            status=False,
            message="No PreUp scripts found"
        )
    
    script_contents = {}
    for path in script_paths:
        try:
            async with aiofiles.open(path, 'r') as f:
                script_contents[path] = await f.read()
        except (IOError, OSError) as e:
            script_contents[path] = f"Error reading file: {str(e)}"
    
    return StandardResponse(
        status=True,
        data={
            "paths": script_paths,
            "contents": script_contents,
            "raw_preup": Configurations[configurationName].PreUp
        }
    )


@router.post('/getConfigTablesPostUp', response_model=StandardResponse)
async def get_config_tables_postup(
    script_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get PostUp iptables script"""
    configurationName = script_data.get('configurationName')
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    script_paths = Configurations[configurationName].getPostUp()
    
    if not script_paths:
        return StandardResponse(
            status=False,
            message="No PostUp scripts found"
        )
    
    script_contents = {}
    for path in script_paths:
        try:
            async with aiofiles.open(path, 'r') as f:
                script_contents[path] = await f.read()
        except (IOError, OSError) as e:
            script_contents[path] = f"Error reading file: {str(e)}"
    
    return StandardResponse(
        status=True,
        data={
            "paths": script_paths,
            "contents": script_contents,
            "raw_postup": Configurations[configurationName].PostUp
        }
    )


@router.post('/getConfigTablesPostDown', response_model=StandardResponse)
async def get_config_tables_postdown(
    script_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get PostDown iptables script"""
    configurationName = script_data.get('configurationName')
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    script_paths = Configurations[configurationName].getPostDown()
    
    if not script_paths:
        return StandardResponse(
            status=False,
            message="No PostDown scripts found"
        )
    
    script_contents = {}
    for path in script_paths:
        try:
            async with aiofiles.open(path, 'r') as f:
                script_contents[path] = await f.read()
        except (IOError, OSError) as e:
            script_contents[path] = f"Error reading file: {str(e)}"
    
    return StandardResponse(
        status=True,
        data={
            "paths": script_paths,
            "contents": script_contents,
            "raw_postdown": Configurations[configurationName].PostDown
        }
    )


@router.post('/getConfigTablesPreDown', response_model=StandardResponse)
async def get_config_tables_predown(
    script_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get PreDown iptables script"""
    configurationName = script_data.get('configurationName')
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    script_paths = Configurations[configurationName].getPreDown()
    
    if not script_paths:
        return StandardResponse(
            status=False,
            message="No PreDown scripts found"
        )
    
    script_contents = {}
    for path in script_paths:
        try:
            async with aiofiles.open(path, 'r') as f:
                script_contents[path] = await f.read()
        except (IOError, OSError) as e:
            script_contents[path] = f"Error reading file: {str(e)}"
    
    return StandardResponse(
        status=True,
        data={
            "paths": script_paths,
            "contents": script_contents,
            "raw_predown": Configurations[configurationName].PreDown
        }
    )


@router.post('/updateConfigTablesPreUp', response_model=StandardResponse)
@handle_errors("Failed to update PreUp script")
async def update_config_tables_preup(
    update_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update PreUp iptables script"""
    configurationName = update_data.get('configurationName')
    script_content = update_data.get('content')
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    if script_content is None:
        return StandardResponse(
            status=False,
            message="Please provide script content"
        )
    
    config = Configurations[configurationName]
    script_paths = config.getPreUp()

    if not script_paths:
        success, msg, path = await _create_and_persist_hook_script(config, 'PreUp', script_content)
        return StandardResponse(
            status=success,
            message=msg or "PreUp script created successfully",
            data={"path": path} if path else None,
        )

    # Validate before overwriting existing script.
    iptables_dir = DashboardConfig.GetConfig("Server", "iptable_rules_path")[1]
    ok, reason, line_no = validate_hook_script(script_content, iptables_dir)
    if not ok:
        return StandardResponse(
            status=False,
            message=f"Script validation failed: {reason}"
        )

    for path in script_paths:
        async with aiofiles.open(path, 'w') as f:
            await f.write(script_content)
        os.chmod(path, 0o755)
    return StandardResponse(
        status=True,
        message="PreUp script updated successfully"
    )


@router.post('/updateConfigTablesPostUp', response_model=StandardResponse)
@handle_errors("Failed to update PostUp script")
async def update_config_tables_postup(
    update_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update PostUp iptables script"""
    configurationName = update_data.get('configurationName')
    script_content = update_data.get('content')
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    if script_content is None:
        return StandardResponse(
            status=False,
            message="Please provide script content"
        )
    
    config = Configurations[configurationName]
    script_paths = config.getPostUp()

    if not script_paths:
        success, msg, path = await _create_and_persist_hook_script(config, 'PostUp', script_content)
        return StandardResponse(
            status=success,
            message=msg or "PostUp script created successfully",
            data={"path": path} if path else None,
        )

    # Validate before overwriting existing script.
    iptables_dir = DashboardConfig.GetConfig("Server", "iptable_rules_path")[1]
    ok, reason, line_no = validate_hook_script(script_content, iptables_dir)
    if not ok:
        return StandardResponse(
            status=False,
            message=f"Script validation failed: {reason}"
        )

    for path in script_paths:
        async with aiofiles.open(path, 'w') as f:
            await f.write(script_content)
        os.chmod(path, 0o755)
    return StandardResponse(
        status=True,
        message="PostUp script updated successfully"
    )


@router.post('/updateConfigTablesPreDown', response_model=StandardResponse)
@handle_errors("Failed to update PreDown script")
async def update_config_tables_predown(
    update_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update PreDown iptables script"""
    configurationName = update_data.get('configurationName')
    script_content = update_data.get('content')
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    if script_content is None:
        return StandardResponse(
            status=False,
            message="Please provide script content"
        )
    
    config = Configurations[configurationName]
    script_paths = config.getPreDown()

    if not script_paths:
        success, msg, path = await _create_and_persist_hook_script(config, 'PreDown', script_content)
        return StandardResponse(
            status=success,
            message=msg or "PreDown script created successfully",
            data={"path": path} if path else None,
        )

    # Validate before overwriting existing script.
    iptables_dir = DashboardConfig.GetConfig("Server", "iptable_rules_path")[1]
    ok, reason, line_no = validate_hook_script(script_content, iptables_dir)
    if not ok:
        return StandardResponse(
            status=False,
            message=f"Script validation failed: {reason}"
        )

    for path in script_paths:
        async with aiofiles.open(path, 'w') as f:
            await f.write(script_content)
        os.chmod(path, 0o755)
    return StandardResponse(
        status=True,
        message="PreDown script updated successfully"
    )


@router.post('/updateConfigTablesPostDown', response_model=StandardResponse)
@handle_errors("Failed to update PostDown script")
async def update_config_tables_postdown(
    update_data: Dict[str, str],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Update PostDown iptables script"""
    configurationName = update_data.get('configurationName')
    script_content = update_data.get('content')
    
    if not configurationName or configurationName not in Configurations.keys():
        return StandardResponse(
            status=False,
            message="Please provide a valid configuration name"
        )
    
    if script_content is None:
        return StandardResponse(
            status=False,
            message="Please provide script content"
        )
    
    config = Configurations[configurationName]
    script_paths = config.getPostDown()

    if not script_paths:
        success, msg, path = await _create_and_persist_hook_script(config, 'PostDown', script_content)
        return StandardResponse(
            status=success,
            message=msg or "PostDown script created successfully",
            data={"path": path} if path else None,
        )

    # Validate before overwriting existing script.
    iptables_dir = DashboardConfig.GetConfig("Server", "iptable_rules_path")[1]
    ok, reason, line_no = validate_hook_script(script_content, iptables_dir)
    if not ok:
        return StandardResponse(
            status=False,
            message=f"Script validation failed: {reason}"
        )

    for path in script_paths:
        async with aiofiles.open(path, 'w') as f:
            await f.write(script_content)
        os.chmod(path, 0o755)
    return StandardResponse(
        status=True,
        message="PostDown script updated successfully"
    )
