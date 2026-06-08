"""
Thread Pool and Process Pool API endpoints.

Extracted from core_api.py: lines 2124-2438.
"""
import logging
import time
from typing import Dict, Any

from fastapi import APIRouter, Depends

from ...models.responses import StandardResponse
from ...modules.Async import (
    thread_pool, bulk_peer_status_check, redis_bulk_operations,
    file_operations, wg_command_operations, process_pool,
    bulk_peer_processing, bulk_peer_validation,
    bulk_peer_encryption, bulk_usage_analysis, bulk_qr_generation
)
from ...modules.Security.fastapi_dependencies import require_authentication
from ._error_handler import handle_errors

logger = logging.getLogger('wiregate')

router = APIRouter()


# ============================================================================
# Thread Pool API Endpoints
# ============================================================================

@router.get('/threadPool/status', response_model=StandardResponse)
@handle_errors("Failed to get thread pool status")
async def thread_pool_status(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get thread pool status and statistics"""
    status = {
        'active': thread_pool.executor is not None,
        'max_workers': thread_pool.max_workers,
        'thread_count': thread_pool.active_workers
    }
    return StandardResponse(status=True, data=status)


@router.post('/threadPool/bulkPeerStatus', response_model=StandardResponse)
@handle_errors("Failed to check bulk peer status")
async def bulk_peer_status(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Check status of multiple peers in parallel using thread pool"""
    peer_ids = bulk_data.get('peer_ids', [])
    config_name = bulk_data.get('config_name')
    
    if not peer_ids:
        return StandardResponse(status=False, message="No peer IDs provided")
    
    results = bulk_peer_status_check(peer_ids, config_name)
    
    return StandardResponse(
        status=True,
        data={
            'results': results,
            'total_checked': len(results),
            'successful': len([r for r in results if r.get('status') == 'connected'])
        }
    )


@router.post('/threadPool/bulkRedisOps', response_model=StandardResponse)
@handle_errors("Failed to execute bulk Redis operations")
async def bulk_redis_ops(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Execute multiple Redis operations in parallel using thread pool"""
    operations = bulk_data.get('operations', [])
    
    if not operations:
        return StandardResponse(status=False, message="No operations provided")
    
    results = redis_bulk_operations(operations)
    
    return StandardResponse(
        status=True,
        data={
            'results': results,
            'total_operations': len(results),
            'successful': len([r for r in results if r is not None and 'error' not in str(r)])
        }
    )


@router.post('/threadPool/bulkFileOps', response_model=StandardResponse)
@handle_errors("Failed to execute bulk file operations")
async def bulk_file_ops(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Execute multiple file operations in parallel using thread pool"""
    operations = bulk_data.get('operations', [])
    
    if not operations:
        return StandardResponse(status=False, message="No operations provided")
    
    results = file_operations(operations)
    
    return StandardResponse(
        status=True,
        data={
            'results': results,
            'total_operations': len(results),
            'successful': len([r for r in results if r is not None and 'error' not in str(r)])
        }
    )


@router.post('/threadPool/bulkWgCommands', response_model=StandardResponse)
@handle_errors("Failed to execute bulk WG commands")
async def bulk_wg_commands(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Execute multiple WireGuard commands in parallel using thread pool"""
    commands = bulk_data.get('commands', [])
    
    if not commands:
        return StandardResponse(status=False, message="No commands provided")
    
    results = wg_command_operations(commands)
    
    return StandardResponse(
        status=True,
        data={
            'results': results,
            'total_commands': len(results),
            'successful': len([r for r in results if r.get('success', False)])
        }
    )


# ============================================================================
# Process Pool API Endpoints
# ============================================================================

@router.get('/processPool/status', response_model=StandardResponse)
@handle_errors("Failed to get process pool status")
async def process_pool_status(
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Get process pool status and statistics"""
    status = {
        'active': process_pool.pool is not None,
        'max_workers': process_pool.max_workers,
        'process_count': process_pool.active_workers
    }
    return StandardResponse(status=True, data=status)


@router.post('/processPool/bulkPeerProcessing', response_model=StandardResponse)
@handle_errors("Failed to process bulk peers")
async def bulk_peer_processing_api(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Process multiple peers in parallel using process pool"""
    peers_data = bulk_data.get('peers_data', [])
    
    if not peers_data:
        return StandardResponse(status=False, message="No peer data provided")
    
    results = bulk_peer_processing(peers_data)
    
    return StandardResponse(
        status=True,
        data={
            'results': results,
            'total_processed': len(results),
            'successful': len([r for r in results if r is not None])
        }
    )


@router.post('/processPool/bulkPeerValidation', response_model=StandardResponse)
@handle_errors("Failed to validate bulk peers")
async def bulk_peer_validation_api(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Validate multiple peers in parallel using process pool"""
    peers_data = bulk_data.get('peers_data', [])
    
    if not peers_data:
        return StandardResponse(status=False, message="No peer data provided")
    
    results = bulk_peer_validation(peers_data)
    valid_count = len([r for r in results if r.get('valid', False)])
    
    return StandardResponse(
        status=True,
        data={
            'results': results,
            'total_validated': len(results),
            'valid_count': valid_count,
            'invalid_count': len(results) - valid_count
        }
    )


@router.post('/processPool/bulkPeerEncryption', response_model=StandardResponse)
@handle_errors("Failed to encrypt bulk peers")
async def bulk_peer_encryption_api(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Encrypt multiple peers in parallel using process pool"""
    peers_data = bulk_data.get('peers_data', [])
    
    if not peers_data:
        return StandardResponse(status=False, message="No peer data provided")
    
    results = bulk_peer_encryption(peers_data)
    
    return StandardResponse(
        status=True,
        data={
            'results': results,
            'total_encrypted': len(results),
            'successful': len([r for r in results if r is not None])
        }
    )


@router.post('/processPool/bulkUsageAnalysis', response_model=StandardResponse)
@handle_errors("Failed to analyze bulk usage")
async def bulk_usage_analysis_api(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Analyze usage patterns for multiple peers in parallel using process pool"""
    usage_data_list = bulk_data.get('usage_data_list', [])
    
    if not usage_data_list:
        return StandardResponse(status=False, message="No usage data provided")
    
    results = bulk_usage_analysis(usage_data_list)
    
    return StandardResponse(
        status=True,
        data={
            'results': results,
            'total_analyzed': len(results),
            'successful': len([r for r in results if r is not None])
        }
    )


@router.post('/processPool/bulkQrGeneration', response_model=StandardResponse)
@handle_errors("Failed to generate bulk QR codes")
async def bulk_qr_generation_api(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Generate QR codes for multiple peers in parallel using process pool"""
    peer_data_list = bulk_data.get('peer_data_list', [])
    
    if not peer_data_list:
        return StandardResponse(status=False, message="No peer data provided")
    
    results = bulk_qr_generation(peer_data_list)
    
    return StandardResponse(
        status=True,
        data={
            'results': results,
            'total_generated': len(results),
            'successful': len([r for r in results if r is not None])
        }
    )


@router.post('/processPool/performanceTest', response_model=StandardResponse)
@handle_errors("Failed to run performance test")
async def process_pool_performance_test(
    bulk_data: Dict[str, Any],
    user: Dict[str, Any] = Depends(require_authentication)
):
    """Test process pool performance with CPU-intensive tasks"""
    task_count = bulk_data.get('task_count', 10)
    
    # Generate test data
    test_peers = []
    for i in range(task_count):
        test_peers.append({
            'id': f'test_peer_{i}',
            'name': f'Test Peer {i}',
            'public_key': 'A' * 44 + '=',
            'allowed_ips': f'10.0.0.{i}/32',
            'endpoint': f'example.com:{51820 + i}'
        })
    
    start_time = time.time()
    results = bulk_peer_processing(test_peers)
    end_time = time.time()
    duration = end_time - start_time
    
    return StandardResponse(
        status=True,
        data={
            'results': results,
            'task_count': task_count,
            'duration': duration,
            'tasks_per_second': task_count / duration if duration > 0 else 0,
            'avg_time_per_task': duration / task_count if task_count > 0 else 0
        }
    )
